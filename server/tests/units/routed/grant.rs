//! A sender on another Deck exercises each Grant mode against the original
//! receive position. Replay and losing a race must not allocate another child.
use super::{
    Fast,
    delivery::{self, caller, close, finish, issue, open, retire_role, retire_route},
    race::{self, Competitor, Order},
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
    fn label(self) -> &'static str {
        match self {
            Self::Share => "Grant Share",
            Self::Transfer => "Grant Transfer",
            Self::Derive => "Grant Derive",
        }
    }

    fn reserve(
        self,
        script: &mut Script,
        receive: u64,
        branch: u64,
        export: u64,
        competitor: Option<Competitor>,
    ) {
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
        if let Some(other) = competitor {
            if other != Competitor::Exit {
                // Park Cancel now. With Revoke, service it after the race
                // to verify that the receiver still sees the original winner.
                script.outcome(&[3, 0, receive, 1]);
            }
            return;
        }
        script.call(&[6, 0, receive, 1], &[1, 0]);
        script.call(&[6, 0, receive, 1], &[2, 8, export]);
        script.call(&[7, 0, receive, 1], &[]);
    }

    fn deliver(
        self,
        script: &mut Script,
        source: u64,
        deliver: u64,
        [lo, hi]: [u64; 2],
        racing: bool,
    ) {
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
        if racing {
            return script.outcome(allowed);
        }
        script.reject(denied, 2);
        script.replay(allowed, &[1]);
        script.call(&[8, 0, deliver, 1, lo, hi, 2], &[2, 8, 1]);
        script.call(&[9, 0, deliver, 1, lo, hi, 2], &[]);
    }
}

#[inline(never)]
pub(in super::super) fn check(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
) {
    static mut ISSUERS: [MaybeUninit<Issuer>; 4] = [const { MaybeUninit::uninit() }; 4];
    const GRANTS: [Grant; 3] = [Grant::Share, Grant::Transfer, Grant::Derive];
    const COUNT: usize = GRANTS.len() * (1 + race::TRIALS.len());
    static mut SERVICES: [MaybeUninit<Provider<1, 1, 1>>; COUNT] =
        [const { MaybeUninit::uninit() }; COUNT];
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
    let mut services = unsafe { &mut *(&raw mut SERVICES) }.iter_mut();
    for grant in GRANTS {
        for trial in core::iter::once(None).chain(race::TRIALS.into_iter().map(Some)) {
            run(
                exec,
                binding,
                permit,
                supplies,
                roles,
                class,
                grant,
                trial,
                services.next().unwrap(),
            );
        }
    }
    assert!(services.next().is_none());
    write(
        "PASS routed Grant races: two Decks, Cancel, Deliver revocation, receiver End, original winner and abandoned receipts retired\n",
    );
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
    trial: Option<(Competitor, Order)>,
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
    let (receive, r, _) = issue(roles[0], &home, &receiver, supplies);
    let (branch, b, _) = issue(roles[1], &home, &receiver, supplies);
    let (deliver, d, revoke) = issue(roles[2], &home, &sender, supplies);
    let (target, source, _) = issue(roles[3], &resources, &sender, supplies);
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
        let unit = caller(exec, index, binding, permit, cage);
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
            grant.reserve(
                &mut script,
                r.word(),
                b.word(),
                export,
                trial.map(|(other, _)| other),
            );
        } else {
            grant.deliver(
                &mut script,
                source.word(),
                d.word(),
                route.id().words(),
                trial.is_some(),
            );
        }
        let expected = match trial {
            Some((Competitor::Cancel | Competitor::Revoke, _)) if index == 0 => 2,
            Some(_) => 1,
            None => 4,
        };
        assert_eq!(script.finish(), expected);
        (unit, route)
    });
    let origin = CageSource::from_owner(&sender);
    let destination = CageSource::from_owner(&receiver);
    let original = origin.resolve_wire(source).unwrap();
    let word = Handle::from_word(export).unwrap();
    let check_source = |delivered: bool| {
        let transferred = delivered && matches!(grant, Grant::Transfer);
        let expected = if transferred {
            Err(SourceError::Cage(cage::Error::StaleHandle))
        } else {
            Ok(original)
        };
        assert_eq!(origin.resolve_wire(source), expected);
    };
    let (pair, delivered) = if let Some((other, order)) = trial {
        let result = race::run(
            exec,
            service,
            pair,
            revoke,
            other,
            order,
            race::Operation::Grant(grant.label()),
        );
        assert_eq!(receiver.reference().advance_receive_retirement(), Ok(false));
        result
    } else {
        let depart = |i: usize| delivery::depart(exec, i, pair[i].0);
        let serve = |index: usize| {
            assert_eq!(
                service.service_call(Domain::Cage, &pair[index].1, room, set),
                Ok(true)
            );
            depart(index);
        };
        for (index, (unit, _)) in pair.iter().enumerate() {
            admission::submit(units, room, *unit).unwrap();
            depart(index);
            serve(index);
        }
        check_source(false);
        assert_eq!(
            destination.resolve_wire(word),
            Err(SourceError::Cage(cage::Error::StaleHandle))
        );
        assert!(matches!(child(), RecordDiscovery::End));
        serve(0); // Pending after rejection.
        serve(1); // Deliver, replay locally and park on InspectDelivery.
        // The first delivery publishes one local handle before either side
        // forgets its history. It must still resolve after both callers exit.
        check_source(true);
        let installed = destination.resolve_wire(word).unwrap();
        for i in [0, 1, 0, 1] {
            serve(i);
        }
        for (unit, _) in &pair {
            finish(exec, *unit);
        }
        assert_eq!(destination.resolve_wire(word), Ok(installed));
        assert_eq!(service.advance_receives(), Ok(false));
        assert_eq!(service.advance_history(Domain::Cage), Ok(false));

        (pair, true)
    };
    // A transfer consumes the original position. Share keeps the same
    // branch alive, whereas the narrowed child owes its parent until reclaimed.
    let received = destination.resolve_wire(word);
    if !delivered {
        assert_eq!(received, Err(SourceError::Cage(cage::Error::StaleHandle)));
    }
    check_source(delivered);
    if !delivered || !matches!(grant, Grant::Transfer) {
        origin.release(original, Fast).unwrap();
    }
    let derived = match grant {
        Grant::Derive if delivered => {
            assert_eq!(root.reclaim(Fast), Err(pend::Error::References));
            let RecordDiscovery::Found(child) = child() else {
                panic!("missing child")
            };
            assert_eq!(child.reclaim(Fast), Err(pend::Error::Installed));
            Some(child)
        }
        _ => {
            if delivered {
                assert_eq!(root.reclaim(Fast), Err(pend::Error::Installed));
            }
            assert!(matches!(child(), RecordDiscovery::End));
            None
        }
    };
    if delivered {
        destination.release(received.unwrap(), Fast).unwrap();
    }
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
