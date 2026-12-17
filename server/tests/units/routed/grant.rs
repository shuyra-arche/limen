//! Both caller Units exercise the original Grant position before and after
//! publication. Route replay must not repeat the grant or allocate another child.
use super::super::other_deck;
use super::{
    Fast,
    delivery::{close, depart_local, finish, issue, local, open, retire_role, retire_route},
    script::{DONE, REJECTED, Script},
    write,
};
use core::mem::MaybeUninit;
use limen_server::utils::sync::treaty::TurnAcquireError;
use limen_server::{
    basis::{
        cage::{self, CageStorage},
        nest::DeckPermit,
        pend::{
            self, BranchRevoker, HoldingAccess, RecordCursor, RecordDiscovery,
            role::{Class, Issuer, Limit},
        },
        unit::{End, UnitId},
    },
    cross::{
        admission,
        continuation::ending,
        custody::internal::Binding,
        holding::{CageSource, SourceError},
        occupancy::{entry, leave},
    },
    units::{
        delivery::{Domain, Provider, Roles, Subject},
        request::{RouteAccess, RouteSlot},
    },
};
use limen_treaty::model::Handle;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Competitor {
    Cancel,
    Revoke,
    Exit,
}

#[derive(Clone, Copy)]
enum Order {
    BeforeGrant,
    Concurrent,
    AfterGrant,
}

#[derive(Clone, Copy)]
enum Grant {
    Share,
    Transfer,
    Derive,
    Race(Competitor, Order),
}

impl Grant {
    fn reserve(self, script: &mut Script, receive: u64, branch: u64, export: u64) {
        let (mode, ceiling) = match self {
            Self::Share | Self::Race(..) => (1, 7),
            Self::Transfer => (4, 7),
            Self::Derive => (2, 1),
        };
        script.call(
            &[
                1, 0, receive, branch, 1, mode, 1, 10, 11, 3, 0x501, 1, ceiling,
            ],
            &[1],
        );
        if let Self::Race(other, _) = self {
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
            Self::Race(..) => return script.outcome(&share),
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
    const TRIALS: [Grant; 12] = [
        Grant::Share,
        Grant::Transfer,
        Grant::Derive,
        Grant::Race(Competitor::Cancel, Order::BeforeGrant),
        Grant::Race(Competitor::Cancel, Order::Concurrent),
        Grant::Race(Competitor::Cancel, Order::AfterGrant),
        Grant::Race(Competitor::Revoke, Order::BeforeGrant),
        Grant::Race(Competitor::Revoke, Order::Concurrent),
        Grant::Race(Competitor::Revoke, Order::AfterGrant),
        Grant::Race(Competitor::Exit, Order::BeforeGrant),
        Grant::Race(Competitor::Exit, Order::Concurrent),
        Grant::Race(Competitor::Exit, Order::AfterGrant),
    ];
    static mut SERVICES: [MaybeUninit<Provider<1, 1, 1>>; TRIALS.len()] =
        [const { MaybeUninit::uninit() }; TRIALS.len()];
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
    for (grant, service) in TRIALS.into_iter().zip(services) {
        run(
            exec, binding, permit, supplies, roles, class, grant, service,
        );
    }
    write(
        "PASS routed Grant races: two harts, Cancel, Deliver revocation, receiver End, original winner and abandoned receipts retired\n",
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
        let expected = match grant {
            Grant::Race(Competitor::Cancel | Competitor::Revoke, _) if index == 0 => 2,
            Grant::Race(..) => 1,
            _ => 4,
        };
        assert_eq!(script.finish(), expected);
        (unit, route)
    });
    let origin = CageSource::from_owner(&sender);
    let destination = CageSource::from_owner(&receiver);
    let original = origin.resolve_wire(source).unwrap();
    let word = Handle::from_word(export).unwrap();
    let (pair, received) = if let Grant::Race(other, order) = grant {
        let (pair, delivered) = race(exec, service, pair, revoke, other, order);
        assert_eq!(receiver.reference().advance_receive_retirement(), Ok(false));
        assert_eq!(origin.resolve_wire(source), Ok(original));
        let received = destination.resolve_wire(word);
        if !delivered {
            assert_eq!(received, Err(SourceError::Cage(cage::Error::StaleHandle)));
        }
        (pair, delivered.then(|| received.unwrap()))
    } else {
        let depart = |i: usize| depart_local(exec, pair[i].0);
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

        (pair, Some(received))
    };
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
            if received.is_some() {
                assert_eq!(root.reclaim(Fast), Err(pend::Error::Installed));
            }
            assert!(matches!(child(), RecordDiscovery::End));
            None
        }
    };
    if let Some(received) = received {
        destination.release(received, Fast).unwrap();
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

type Pair = [(UnitId, RouteAccess); 2];

/// Both callers have left their actual occupancies before the two resident
/// dispatchers compete. Neither caller forgets the final Route or business result.
#[inline(never)]
fn race(
    exec: &'static guest::execution::Resident,
    service: &'static Provider<1, 1, 1>,
    [(receiver, receive), (sender, deliver)]: Pair,
    revoke: BranchRevoker,
    other: Competitor,
    order: Order,
) -> (Pair, bool) {
    let (units, room, set) = (&exec.units, &exec.room, &exec.dispatchers);
    let serve_receiver = || {
        assert_eq!(
            service.service_call(Domain::Cage, &receive, room, set),
            Ok(true)
        )
    };
    admission::submit(units, room, receiver).unwrap();
    depart_local(exec, receiver);
    serve_receiver();
    depart_local(exec, receiver);
    admission::submit(units, room, sender).unwrap();
    depart_local(exec, sender);
    let mut revoke_busy = false;
    let mut compete = || match other {
        Competitor::Cancel => serve_receiver(),
        Competitor::Exit => ending::finish_end(units, room, receiver).unwrap(),
        Competitor::Revoke => match revoke.revoke() {
            Ok(_) => (),
            Err(pend::Error::Acquire(TurnAcquireError::Busy))
                if matches!(order, Order::Concurrent) =>
            {
                revoke_busy = true
            }
            Err(err) => panic!("unexpected revocation {err:?}"),
        },
    };
    // Replay both serial orders as controls. Each case starts from fresh
    // roots and the same real departed calls as the two-hart execution.
    let deliver = match order {
        Order::Concurrent => other_deck::race(service, deliver, compete),
        Order::BeforeGrant | Order::AfterGrant => {
            if matches!(order, Order::BeforeGrant) {
                compete();
            }
            assert_eq!(
                service.service_call(Domain::Cage, &deliver, room, set),
                Ok(true)
            );
            if matches!(order, Order::AfterGrant) {
                compete();
            }
            deliver
        }
    };
    // In the revocation case, settle the delivery first. A refused fast
    // attempt can now finish after the competing pins have gone.
    let retire = || {
        revoke.revoke().unwrap();
        service.advance_history(Domain::Cage).unwrap()
    };
    let early = (other == Competitor::Revoke).then(|| {
        let retired = retire();
        serve_receiver();
        retired
    });
    // A simultaneous Cancel and Grant can make either caller ready first.
    let mut pending = [
        Some(sender),
        (other != Competitor::Exit).then_some(receiver),
    ];
    while pending.iter().any(Option::is_some) {
        let call = entry::enter(units, room, set, exec.terminal)
            .unwrap()
            .unwrap();
        let unit = call.unit();
        let pos = pending
            .iter_mut()
            .find(|p| **p == Some(unit))
            .expect("unexpected Grant caller");
        *pos = None;
        leave::vacate(units, room, set, call).unwrap();
        ending::finish_end(units, room, unit).unwrap();
    }
    let refusal = if other == Competitor::Revoke { 2 } else { 3 };
    // Grant and Cancel discover authorities in shared pools. Either can
    // return Busy before publication. A rejected sequence has no effect.
    // Neither the serial controls nor receiver End races admit this result.
    const BUSY: u64 = 12;
    let (delivered, grant_busy) = match units.reap(sender).unwrap() {
        End::Returned { value } if value == (DONE | 1) => (true, false),
        End::Returned { value } if value == (REJECTED | refusal) => (false, false),
        End::Returned { value }
            if value == (REJECTED | BUSY)
                && matches!(order, Order::Concurrent)
                && matches!(other, Competitor::Cancel | Competitor::Revoke) =>
        {
            (false, true)
        }
        end => panic!("unexpected Grant result {end:?}"),
    };
    match order {
        Order::BeforeGrant => assert!(!delivered),
        Order::Concurrent => assert!(!revoke_busy || delivered || grant_busy),
        Order::AfterGrant => assert!(delivered),
    }
    let result = match other {
        Competitor::Exit => 0x759,
        _ if delivered => DONE | 2,
        _ => DONE | 3,
    };
    let receiver_end = units.reap(receiver).unwrap();
    let cancel_busy = receiver_end
        == End::Returned {
            value: REJECTED | BUSY,
        };
    if cancel_busy {
        assert!(matches!(
            (other, order),
            (Competitor::Cancel, Order::Concurrent)
        ));
        // A refused Cancel cannot make a Grant stale. Either the Grant
        // committed, or both calls refused and only exit can drain the slot.
        assert!(delivered || grant_busy);
    } else {
        assert_eq!(receiver_end, End::Returned { value: result });
    }
    // If End won, the peer's idle step may already have retired the receipt.
    let removed = service.advance_receives().unwrap();
    assert!(removed || (!delivered && other == Competitor::Exit));
    assert_eq!(service.advance_receives(), Ok(false));
    let retired = early.unwrap_or_else(|| {
        assert_eq!(service.advance_history(Domain::Cage), Ok(false));
        retire()
    });
    assert_eq!(retired, delivered);
    assert_eq!(service.advance_history(Domain::Cage), Ok(false));
    write(match other {
        Competitor::Cancel => "routed Grant/Cancel ",
        Competitor::Revoke => "routed Grant/Revoke ",
        Competitor::Exit => "routed Grant/End ",
    });
    write(match order {
        Order::BeforeGrant => "before ",
        Order::Concurrent => "concurrent ",
        Order::AfterGrant => "after ",
    });
    write(if delivered {
        "delivered=1"
    } else {
        "delivered=0"
    });
    if grant_busy {
        write(" busy=1");
    }
    if cancel_busy {
        write(" cancel_busy=1");
    }
    if revoke_busy {
        write(" revoke_busy=1");
    }
    write("\n");
    ([(receiver, receive), (sender, deliver)], delivered)
}
