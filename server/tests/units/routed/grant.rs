//! Both caller Units exercise the original Grant position before and after
//! publication. Route replay must not repeat the grant or allocate another child.
use super::{
    Fast,
    delivery::{close, depart_local, finish, issue, local, open, retire_role, retire_route},
    script::Script,
    write,
};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{self, CageStorage},
        nest::DeckPermit,
        pend::{
            self, HoldingAccess, RecordCursor, RecordDiscovery,
            role::{Class, Issuer, Limit},
        },
    },
    cross::{
        admission,
        custody::internal::Binding,
        holding::{CageSource, SourceError},
    },
    units::{
        delivery::{Domain, Provider, Roles, Subject},
        request::RouteSlot,
    },
};
use limen_treaty::model::Handle;

#[derive(Clone, Copy)]
enum Grant {
    Share,
    Transfer,
    Derive,
}

impl Grant {
    fn reserve(self, script: &mut Script, receive: u64, branch: u64, export: u64) {
        let (mode, ceiling) = match self {
            Self::Share => (1, 7),
            Self::Transfer => (4, 7),
            Self::Derive => (2, 1),
        };
        script.call(
            &[
                1, 0, receive, branch, 1, mode, 1, 10, 11, 3, 0x501, 1, ceiling,
            ],
            &[1],
        );
        script.call(&[6, 0, receive, 1], &[1, 0]);
        script.call(&[6, 0, receive, 1], &[2, 8, export]);
        script.call(&[7, 0, receive, 1], &[]);
    }

    fn deliver(self, script: &mut Script, source: u64, deliver: u64, [lo, hi]: [u64; 2]) {
        let share = [2, 0, source, deliver, 1, 1, 0];
        let transfer = [2, 0, source, deliver, 1, 3, 0];
        // The parent could grant both bits, but the destination allows only Share.
        let excessive = [2, 0, source, deliver, 1, 2, 1, 3, 0x501, 1, 3];
        let child = [2, 0, source, deliver, 1, 2, 1, 3, 0x501, 1, 1];
        let (denied, allowed): (&[u64], &[u64]) = match self {
            Self::Share => (&transfer, &share),
            Self::Transfer => (&share, &transfer),
            Self::Derive => (&excessive, &child),
        };
        script.reject(denied, 2);
        script.replay(allowed, &[1]);
        script.call(&[8, 0, deliver, 1, lo, hi, 2], &[2, 8, 1]);
        script.call(&[9, 0, deliver, 1, lo, hi, 2], &[]);
    }
}

#[inline(never)]
pub(super) fn check(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
) {
    static mut ISSUERS: [MaybeUninit<Issuer>; 4] = [const { MaybeUninit::uninit() }; 4];
    static mut SERVICES: [MaybeUninit<Provider<1, 1, 1>>; 3] = [const { MaybeUninit::uninit() }; 3];
    let class = Class::new(0x501, 1).unwrap();
    let limits = [
        Limit::new(Class::RECEIVE, 0).unwrap(),
        Limit::new(Class::BRANCH, 0).unwrap(),
        Limit::new(Class::DELIVER, 0).unwrap(),
        Limit::new(class, Limit::SHARE | Limit::TRANSFER | Limit::DERIVE).unwrap(),
    ];
    // One peer owns these slots for the entire fixture. Subsequent runs
    // republish from the same issuers after the exact roots have retired.
    let mut slots = unsafe { &mut *(&raw mut ISSUERS) }.iter_mut();
    let roles = limits.map(|limit| (&*slots.next().unwrap().write(Issuer::new(limit)), limit));
    let services = unsafe { &mut *(&raw mut SERVICES) };
    for (grant, service) in [Grant::Share, Grant::Transfer, Grant::Derive]
        .into_iter()
        .zip(services)
    {
        run(
            exec, binding, permit, supplies, roles, class, grant, service,
        );
    }
    write(
        "PASS routed Grant: Share, Transfer, narrowed Derive, refused excess, replay and exact release\n",
    );
}

#[inline(never)]
fn run(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
    roles: [(&'static Issuer, Limit); 4],
    class: Class,
    grant: Grant,
    storage: &'static mut MaybeUninit<Provider<1, 1, 1>>,
) {
    static USERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static HOME: CageStorage = CageStorage::new();
    static RESOURCES: CageStorage = CageStorage::new();
    static SLOTS: [RouteSlot; 2] = [const { RouteSlot::new() }; 2];
    let (units, room, set) = (&exec.units, &exec.room, &exec.dispatchers);
    let [receiver, sender] = USERS.each_ref().map(|s| s.create().unwrap());
    let home = HOME.create().unwrap();
    let resources = RESOURCES.create().unwrap();
    let segments = supplies.segments.capacity().unwrap().free;
    receiver.supply(supplies.segments, Fast).unwrap();
    let (receive, r) = issue(roles[0], &home, &receiver, supplies);
    let (branch, b) = issue(roles[1], &home, &receiver, supplies);
    let (deliver, d) = issue(roles[2], &home, &sender, supplies);
    let (target, source) = issue(roles[3], &resources, &sender, supplies);
    let RecordDiscovery::Found(root) = target
        .discover_root(supplies.roles, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("missing Grant root")
    };
    let child = || {
        supplies
            .roles
            .discover_child(&mut RecordCursor::default(), 64)
            .unwrap()
    };
    assert!(matches!(child(), RecordDiscovery::End));
    let service = &*storage.write(
        Provider::new(
            units,
            &receiver,
            Roles {
                receive,
                branch,
                deliver,
            },
            Some(Subject {
                identity: [10, 11],
                class,
                target,
                records: supplies.roles,
            }),
            None,
            None,
        )
        .unwrap(),
    );
    let mut export = 0;
    let pair = [0usize, 1].map(|index| {
        let cage = if index == 0 { &receiver } else { &sender };
        let unit = local(exec, index, binding, permit, cage);
        let (route, request, receipt) = open(
            service,
            Domain::Cage,
            unit,
            cage,
            &resources,
            &SLOTS[index],
            supplies,
        );
        let mut script = Script::new(index, request, receipt);
        if index == 0 {
            // The next word follows this generation's last export even
            // when the same CageStorage served a previous User.
            export = receipt + 1;
            grant.reserve(&mut script, r.word(), b.word(), export);
        } else {
            grant.deliver(&mut script, source.word(), d.word(), route.id().words());
        }
        assert_eq!(script.finish(), 4);
        (unit, route)
    });
    let depart = |i: usize| depart_local(exec, pair[i].0);
    let serve = |index: usize| {
        assert_eq!(
            service.service_call(Domain::Cage, &pair[index].1, room, set),
            Ok(true)
        );
        depart(index);
    };
    let origin = CageSource::from_owner(&sender);
    let destination = CageSource::from_owner(&receiver);
    let original = origin.resolve_wire(source).unwrap();
    let word = Handle::from_word(export).unwrap();
    for (index, (unit, _)) in pair.iter().enumerate() {
        admission::submit(units, room, *unit).unwrap();
        depart(index);
        serve(index);
    }
    assert_eq!(origin.resolve_wire(source), Ok(original));
    assert_eq!(
        destination.resolve_wire(word),
        Err(SourceError::Cage(cage::Error::StaleHandle))
    );
    assert!(matches!(child(), RecordDiscovery::End));
    serve(0); // Pending after rejection.
    serve(1); // Deliver, replay locally and park on InspectDelivery.
    let received = destination.resolve_wire(word).unwrap();
    assert_eq!(
        origin.resolve_wire(source),
        match grant {
            Grant::Transfer => Err(SourceError::Cage(cage::Error::StaleHandle)),
            _ => Ok(original),
        }
    );
    for i in [0, 1, 0, 1] {
        serve(i);
    }
    for (unit, _) in &pair {
        finish(exec, *unit);
    }
    assert_eq!(service.advance_receives(), Ok(false));
    assert_eq!(service.advance_history(Domain::Cage), Ok(false));

    // A transfer consumes the original position. Share keeps the same
    // branch alive, whereas the narrowed child owes its parent until reclaimed.
    if !matches!(grant, Grant::Transfer) {
        origin.release(original, Fast).unwrap();
    }
    let derived = match grant {
        Grant::Derive => {
            assert_eq!(root.reclaim(Fast), Err(pend::Error::References));
            let RecordDiscovery::Found(child) = child() else {
                panic!("missing child")
            };
            assert_eq!(child.reclaim(Fast), Err(pend::Error::Installed));
            Some(child)
        }
        _ => {
            assert_eq!(root.reclaim(Fast), Err(pend::Error::Installed));
            assert!(matches!(child(), RecordDiscovery::End));
            None
        }
    };
    destination.release(received, Fast).unwrap();
    if let Some(child) = derived {
        child.reclaim(Fast).unwrap();
        assert!(matches!(
            supplies
                .roles
                .discover_child(&mut RecordCursor::default(), 64)
                .unwrap(),
            RecordDiscovery::End
        ));
    }
    close(&receiver);
    close(&sender);
    assert_eq!(supplies.segments.capacity().unwrap().free, segments);
    for (_, route) in pair {
        retire_route(route, supplies);
    }
    close(&resources);
    close(&home);
    for (issuer, _) in roles {
        retire_role(issuer, supplies);
    }
}
