//! Real Cage/Queue and authority ledgers. The dispatcher and native entry
//! are outside this fixture. Each call starts at the joint business Turn.
use super::*;
use crate::{
    basis::{
        cage::{CageOwner, CageStorage, ObjectSlot},
        copy::{Limits, Queue, Rights},
        pend::{
            HoldingSlot, RootSupply,
            role::{Issuer, Limit, RolePermit},
        },
        unit::{KernelProfile, Stacks, UnitRecord, Units},
    },
    cross::{
        continuation::UnitPool,
        holding::{CAGE_AUTHORITY_TURNS, CageSource, HoldingSource},
    },
    units::delivery::{Messages, Roles, Subject},
    utils::{
        allocator::fund_pend_pool,
        sync::{local, treaty::TurnMode::Fast},
    },
};
use limen_treaty::units::delivery::{CAGE, COPY};
use std::{boxed::Box, sync::Barrier, thread};

fn resident<T>(v: T) -> &'static mut T {
    Box::leak(Box::new(v))
}
fn cage() -> CageOwner {
    resident(CageStorage::new()).create().unwrap()
}
extern "C" fn unused(_: *const ()) -> ! {
    unreachable!()
}

fn issue(
    records: &'static crate::basis::pend::PendPool<RolePermit>,
    home: &CageOwner,
    holder: &CageOwner,
    class: Class,
    bits: u8,
) -> (Published<Target>, Role, crate::basis::pend::BranchRevoker) {
    let limit = Limit::new(class, bits).unwrap();
    let init = holder.reserve_initial(1).unwrap();
    let (object, revoker) = resident(Issuer::new(limit))
        .publish(home.directory(), records, holder, init, limit, Fast)
        .unwrap();
    let handle = holder
        .receipts()
        .initial_result(init)
        .unwrap()
        .unwrap()
        .as_slice()[0];
    holder.receipts().forget(init).unwrap();
    let source = HoldingSource::<RolePermit>::from((CageSource::from_owner(holder), handle))
        .discover()
        .unwrap();
    let mut work = crate::utils::sync::treaty::TurnWorkspace::<CAGE_AUTHORITY_TURNS>::new();
    let mut pins = [const { None }; crate::basis::pend::HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    source.plan_authority(&mut plan).unwrap();
    let access = plan
        .acquire(Fast, |held| source.holding(held))
        .unwrap()
        .unwrap();
    (object, access, revoker)
}

#[test]
fn idle_reclamation_only_defers_contention() {
    use crate::{
        basis::cage::Error as Cage,
        units::request::Error as Route,
        utils::{
            allocator::treaty::pool::Error as Pool, sync::treaty::TurnAcquireError as Acquire,
        },
    };
    assert_eq!(reclaimed(Err(Cage::Acquire(Acquire::Busy))), Ok(false));
    assert_eq!(reclaimed(Err(pend::Error::Pool(Pool::Busy))), Ok(false));
    for error in [Cage::Protection, Cage::WrongAudience] {
        assert_eq!(
            reclaimed(Err(error)),
            Err(DispatchError::Route(Route::Cage(error)))
        );
    }
    for error in [pend::Error::Receiver, pend::Error::Protection] {
        assert_eq!(
            reclaimed(Err(error)),
            Err(DispatchError::Route(Route::Pend(error)))
        );
    }
}

#[test]
fn independent_histories_survive_receive_reuse_and_reject_wrong_roots_and_routes() {
    check_delivery(None);
}

#[derive(Clone, Copy)]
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

impl Order {
    fn race<T: Send>(
        self,
        start: &Barrier,
        grant: impl FnOnce(u64, u64, u64) -> T + Send,
        compete: impl FnOnce(),
    ) -> T {
        // A prepared Turn already pins the role. Exercise withdrawal before
        // planning separately from contention with that pin and the late case.
        match self {
            Order::BeforeGrant => {
                compete();
                grant(1, 1, 3)
            }
            Order::AfterGrant => {
                let result = grant(1, 1, 3);
                compete();
                result
            }
            Order::Concurrent => thread::scope(|scope| {
                let sender = scope.spawn(move || {
                    local::supply::<48>();
                    grant(1, 1, 3)
                });
                start.wait();
                compete();
                sender.join().unwrap()
            }),
        }
    }
}

#[test]
fn grant_and_cancel_compete_for_the_same_receive() {
    check_delivery(Some((Competitor::Cancel, Order::Concurrent)));
}

#[test]
fn grant_and_revocation_order_the_original_registration() {
    check_delivery(Some((Competitor::Revoke, Order::Concurrent)));
}

#[test]
fn grant_and_binding_exit_cannot_strand_the_receive() {
    check_delivery(Some((Competitor::Exit, Order::Concurrent)));
}

#[test]
fn grant_and_cancellation_before_publication() {
    check_delivery(Some((Competitor::Cancel, Order::BeforeGrant)));
}

#[test]
fn grant_and_cancellation_after_publication() {
    check_delivery(Some((Competitor::Cancel, Order::AfterGrant)));
}

#[test]
fn grant_and_revocation_before_publication() {
    check_delivery(Some((Competitor::Revoke, Order::BeforeGrant)));
}

#[test]
fn grant_and_revocation_after_publication() {
    check_delivery(Some((Competitor::Revoke, Order::AfterGrant)));
}

#[test]
fn grant_and_binding_exit_before_publication() {
    check_delivery(Some((Competitor::Exit, Order::BeforeGrant)));
}

#[test]
fn grant_and_binding_exit_after_publication() {
    check_delivery(Some((Competitor::Exit, Order::AfterGrant)));
}

fn check_delivery(race: Option<(Competitor, Order)>) {
    local::supply::<48>();
    let units = Units::new(
        resident(Stacks::<1>::new()),
        resident([UnitRecord::EMPTY]),
        unused,
    );
    let origin = units.vacant().unwrap().binding();
    let units = resident(UnitPool::new(units, KernelProfile::Direct));
    let (sender, receiver, home, resources) = (cage(), cage(), cage(), cage());
    let funded = fund_pend_pool::<RolePermit>();
    let records = funded.supply;
    let issue = |home, holder, class, bits| issue(records, home, holder, class, bits);
    let (receive, r, _) = issue(&home, &receiver, Class::RECEIVE, 0);
    let (branch, b, _) = issue(&home, &receiver, Class::BRANCH, 0);
    let (deliver, d, revoke) = issue(&home, &sender, Class::DELIVER, 1);
    let class = Class::new(0x501, 1).unwrap();
    let (target, s, _) = issue(&resources, &sender, class, 7);
    let (_, stranger, _) = issue(&resources, &sender, Class::DELIVER, 0);
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    sender.reference().plan(&mut plan);
    receiver.reference().plan(&mut plan);
    let (a, z) = plan
        .acquire(Fast, |held| {
            (
                sender.reference().bind(held).unwrap(),
                receiver.reference().bind(held).unwrap(),
            )
        })
        .unwrap();
    let qfund = fund_pend_pool::<copy::Permit>();
    let q = &*resident(Queue::<1>::new());
    let (qowner, pull, _) = q
        .create(Limits {
            message_bytes: 8,
            queued_bytes: 8,
        })
        .unwrap()
        .publish_in(
            resources.directory(),
            resident(ObjectSlot::new()),
            Rights::ALL,
            RootSupply::new(qfund.supply, resident(HoldingSlot::new())),
            Fast,
        )
        .map_err(|(_, e)| e)
        .unwrap();
    let id = qowner.id();
    let p = Provider::<1, 1, 1>::new(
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
            records,
        }),
        Some(Messages {
            identity: [9, 8],
            queue: q,
            id,
            identify: |_, _| Some(([15, 16], [17, 18])),
        }),
        None,
    )
    .unwrap();

    let start = Barrier::new(2);
    let proof = z.proof();
    let run = |contract, words: &[u64], role: Role, operand: Operand, seq, head| {
        let command = Command::capture(contract, words).unwrap();
        let (cage, binding) = if role == r {
            (receiver.reference(), proof)
        } else {
            (sender.reference(), a.proof())
        };
        let domain = if contract == CAGE {
            Domain::Cage
        } else {
            Domain::Copy
        };
        let mut work = TurnWorkspace::<40>::new();
        let mut pins = [const { None }; 16];
        let mut plan = work.plan_with_pins(&mut pins);
        p.owner.plan(&mut plan);
        plan.include(&p.receives);
        plan.include(&p.history(domain).0);
        p.authority(command).0.plan_role(&mut plan);
        role.plan(&mut plan).unwrap();
        p.roles.branch.plan_role(&mut plan);
        q.plan(&mut plan);
        p.subject.as_ref().unwrap().target.plan_role(&mut plan);
        records.plan_publication(&mut plan);
        match operand {
            Operand::Pair(..) => unreachable!(),
            Operand::Role(h) => h.plan(&mut plan).unwrap(),
            Operand::Queue(h) => h.plan(&mut plan).unwrap(),
            _ => (),
        }
        if matches!(race, Some((_, Order::Concurrent))) && matches!(command, Command::Deliver(..)) {
            start.wait();
        }
        let mode = if race.is_some() { TurnMode::Slow } else { Fast };
        plan.acquire(mode, |held| {
            p.apply(
                held,
                domain,
                cage,
                binding,
                origin,
                RequestKey {
                    route: [contract, 42],
                    sequence: seq,
                },
                command,
                role,
                operand,
                head,
            )
        })
        .unwrap()
    };
    let reserve = |seq| {
        run(
            CAGE,
            &[1, 0, 1, 2, 1, 3, 1, 10, 11, 3, 0x501, 1, 7],
            r,
            Operand::Role(b),
            seq,
            None,
        )
    };
    let inspect = |key, hi, seq, op| {
        run(
            CAGE,
            &[op, 0, 2, key, CAGE, hi, seq],
            d,
            Operand::None,
            31,
            None,
        )
    };
    let read = |key, op| run(CAGE, &[op, 0, 1, key], r, Operand::None, 30, None);
    let grant = move |key, mode, seq| {
        run(
            CAGE,
            &[2, 0, 7, 1, key, mode, 0],
            d,
            Operand::Role(s),
            seq,
            None,
        )
    };
    assert!(matches!(reserve(1), Ok(Decision::Word(1))));
    if let Some((other, order)) = race {
        let free = funded.edges.capacity().unwrap().free;
        // Both sides have discovered the same original before either Turn.
        let (_, entry) = p.receives.acquire(|t| t.get(1).unwrap()).unwrap();
        let receive = entry.destination.receive();
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        p.owner.plan(&mut plan);
        let mut binding = Some(z);
        let mut cancel = None;
        let compete =
            || match other {
                Competitor::Revoke => match revoke.revoke() {
                    Ok(_) => (),
                    Err(pend::Error::Acquire(
                        crate::utils::sync::treaty::TurnAcquireError::Busy,
                    )) if matches!(order, Order::Concurrent) => (),
                    Err(error) => panic!("unexpected revoke result {error:?}"),
                },
                Competitor::Exit | Competitor::Cancel => plan
                    .acquire(TurnMode::Slow, |held| {
                        if matches!(other, Competitor::Exit) {
                            binding.take().unwrap().release(held);
                        } else {
                            cancel = Some(p.owner.cancel_bound(held, proof, receive).unwrap());
                        }
                    })
                    .unwrap(),
            };
        let result = order.race(&start, grant, compete);
        let delivered = match (other, result) {
            (_, Ok(Decision::Word(1))) => true,
            (Competitor::Revoke, Err(Rejection::Denied))
            | (Competitor::Exit | Competitor::Cancel, Err(Rejection::Stale)) => false,
            _ => panic!("invalid grant result"),
        };
        match order {
            Order::BeforeGrant => assert!(!delivered),
            Order::AfterGrant => assert!(delivered),
            Order::Concurrent => (),
        }
        if matches!(other, Competitor::Cancel) {
            use crate::basis::cage::Cancel;
            assert_eq!(
                cancel,
                Some(if delivered {
                    Cancel::Delivered
                } else {
                    Cancel::Cancelled
                })
            );
        }
        // Settle the delivery first on revocation. Receiver rights survive.
        if matches!(other, Competitor::Revoke) {
            revoke.revoke().unwrap();
            assert_eq!(p.advance_history(Domain::Cage), Ok(delivered));
            let Ok(Decision::Body(body)) = read(1, 6) else {
                panic!("receiver lost its original result");
            };
            assert_eq!(body.words()[..2], if delivered { [2, 8] } else { [1, 0] });
        }
        if let Some(original) = binding {
            assert_eq!(p.advance_receives(), Ok(false));
            let mut work = TurnWorkspace::<1>::new();
            let mut plan = work.plan();
            p.owner.plan(&mut plan);
            plan.acquire(TurnMode::Slow, |held| original.release(held))
                .unwrap();
        }
        assert_eq!(p.advance_receives(), Ok(true));
        assert_eq!(p.advance_receives(), Ok(false));
        assert_eq!(p.owner.advance_receive_retirement(), Ok(false));
        if !matches!(other, Competitor::Revoke) {
            assert_eq!(p.advance_history(Domain::Cage), Ok(false));
            assert_eq!(inspect(1, 42, 3, 8).is_ok(), delivered);
            revoke.revoke().unwrap();
            assert_eq!(p.advance_history(Domain::Cage), Ok(delivered));
        }
        assert_eq!(p.advance_history(Domain::Cage), Ok(false));
        assert_eq!(
            s.with_borrow(Fast, |b| b.observe().unwrap().holdings)
                .unwrap(),
            1 + usize::from(delivered)
        );
        assert_eq!(funded.edges.capacity().unwrap().free, free);
        return;
    }
    assert_eq!(reserve(1).err(), Some(Rejection::Stale));
    assert_eq!(grant(1, 3, 2).err(), Some(Rejection::Denied));
    assert!(matches!(grant(1, 1, 3), Ok(Decision::Word(1))));
    let Ok(Decision::Body(body)) = read(1, 6) else {
        panic!()
    };
    assert_eq!(body.words()[..2], [2, 8]);
    assert!(matches!(read(1, 7), Ok(Decision::Done)));
    assert!(matches!(reserve(4), Ok(Decision::Word(2))));
    assert_eq!(grant(2, 1, 5).err(), Some(Rejection::Capacity));
    assert_eq!(inspect(1, 43, 3, 8).err(), Some(Rejection::Stale));
    assert_eq!(inspect(2, 42, 3, 8).err(), Some(Rejection::Stale));
    assert_eq!(
        run(
            CAGE,
            &[8, 0, 2, 1, CAGE, 42, 3],
            stranger,
            Operand::None,
            7,
            None
        )
        .err(),
        Some(Rejection::Denied)
    );
    assert_eq!(
        run(COPY, &[6, 0, 2, 1, CAGE, 42, 3], d, Operand::None, 7, None).err(),
        Some(Rejection::Stale)
    );
    // Simulate a retirement Turn missing the edge supply. Unregistration
    // fails before either the record or its contribution may be released.
    let free = funded.edges.capacity().unwrap().free;
    let directory = p.history(Domain::Cage);
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    plan.include(&directory.0);
    let original = RequestKey {
        route: [CAGE, 42],
        sequence: 3,
    };
    assert_eq!(
        plan.acquire(Fast, |held| directory.inspect(held, d, 1, original, true)),
        Ok(Err(Rejection::Denied))
    );
    assert_eq!(funded.edges.capacity().unwrap().free, free);
    assert!(matches!(inspect(1,42,3,8),Ok(Decision::Body(v)) if v.words()==[2,8,1]));
    assert!(matches!(inspect(1, 42, 3, 9), Ok(Decision::Done)));
    assert_eq!(funded.edges.capacity().unwrap().free, free + 1);
    // Derivation publishes both a child and a history Use. The last pool
    // slot cannot cover both, even with two different issuing branches.
    let derive = || {
        run(
            CAGE,
            &[2, 0, 7, 1, 2, 2, 1, 3, 0x501, 1, 0],
            d,
            Operand::Role(s),
            8,
            None,
        )
    };
    let mut reserved = std::vec::Vec::new();
    while funded.edges.capacity().unwrap().free > 1 {
        let mut slot = None;
        funded.edges.reserve(&mut slot).unwrap();
        reserved.push(slot.unwrap());
    }
    let before = funded.records.capacity().unwrap().free;
    assert_eq!(derive().err(), Some(Rejection::Denied));
    assert_eq!(funded.edges.capacity().unwrap().free, 1);
    assert_eq!(funded.records.capacity().unwrap().free, before);
    assert_eq!(inspect(2, 42, 8, 8).err(), Some(Rejection::Stale));
    assert!(matches!(read(2,6),Ok(Decision::Body(v)) if v.words() == [1,0]));
    reserved.pop().unwrap().cancel().ok().unwrap();
    assert!(matches!(derive(), Ok(Decision::Word(1))));
    assert_eq!(funded.edges.capacity().unwrap().free, 0);
    assert_eq!(funded.records.capacity().unwrap().free, before - 1);
    assert!(matches!(inspect(2,42,8,8),Ok(Decision::Body(v)) if v.words()==[2,8,1]));
    for slot in reserved {
        slot.cancel().ok().unwrap();
    }
    assert_eq!(inspect(1, 42, 3, 8).err(), Some(Rejection::Stale));
    assert!(matches!(read(2, 7), Ok(Decision::Done)));

    let reserved = q.reserve(id, pull, 3, Fast).unwrap();
    q.publish(reserved, pull, b"abc", Fast).unwrap();
    let (message, publication) = q.discover_head(id).unwrap();
    let head = Head {
        message,
        payload: publication.payload,
        producer: publication.producer,
    };
    assert!(matches!(
        run(
            CAGE,
            &[1, 0, 1, 2, 3, 9, 8, 8],
            r,
            Operand::Role(b),
            9,
            None
        ),
        Ok(Decision::Word(3))
    ));
    assert!(matches!(
        run(
            COPY,
            &[5, 0, 7, 2, 3],
            d,
            Operand::Queue(pull),
            10,
            Some(head)
        ),
        Ok(Decision::Word(1))
    ));
    assert!(matches!(
        run(
            COPY,
            &[7, 0, 2, 3, COPY, 42, 10],
            d,
            Operand::None,
            11,
            None
        ),
        Ok(Decision::Done)
    ));
    assert!(matches!(read(3,6),Ok(Decision::Body(v)) if v.words()==[2,48,15,16,17,18,3,0x636261]));
    assert!(matches!(read(3, 7), Ok(Decision::Done)));
    assert!(!p.advance_history(Domain::Cage).unwrap());
    revoke.revoke().unwrap();
    let free = funded.edges.capacity().unwrap().free;
    {
        // The original plan keeps the sole reserved pin. Service must be
        // able to continue while this independent caller holds it.
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [None];
        let mut plan = work.plan_with_pins(&mut pins);
        d.plan_authority(&mut plan).unwrap();
        assert_eq!(
            p.advance_history(Domain::Cage),
            Err(pend::Error::Acquire(
                crate::utils::sync::treaty::TurnAcquireError::Busy
            ))
        );
        assert_eq!(reclaimed(p.advance_history(Domain::Cage)), Ok(false));
    }
    // An undersupplied processor cannot enter the retirement Turn. The
    // error is observable and its successor can still return the edge once.
    thread::scope(|scope| {
        scope.spawn(|| {
            use crate::{
                units::request::Error as Route, utils::sync::treaty::TurnAcquireError::Capacity,
            };
            local::supply::<1>();
            assert_eq!(
                reclaimed(p.advance_receives()),
                Err(DispatchError::Route(Route::Cage(
                    crate::basis::cage::Error::Acquire(Capacity)
                )))
            );
            assert_eq!(
                reclaimed(p.advance_history(Domain::Cage)),
                Err(DispatchError::Route(Route::Pend(pend::Error::Acquire(
                    Capacity
                ))))
            );
        });
    });
    assert_eq!(funded.edges.capacity().unwrap().free, free);
    assert_eq!(reclaimed(p.advance_history(Domain::Cage)), Ok(true));
    assert_eq!(funded.edges.capacity().unwrap().free, free + 1);
    assert!(!p.advance_history(Domain::Cage).unwrap());
}

#[test]
fn open_checks_the_exact_request_before_founding_both_route_roots() {
    use crate::units::{delivery::Opening, request::RouteSlot};
    use limen_treaty::units::delivery::OPEN;
    local::supply::<48>();
    let (sender, receiver, home, roles) = (cage(), cage(), cage(), cage());
    let funded = fund_pend_pool::<RolePermit>();
    let grants = fund_pend_pool::<Grant>();
    let records = funded.supply;
    let (receive, r, _) = issue(records, &home, &receiver, Class::RECEIVE, 0);
    let (branch, b, _) = issue(records, &home, &receiver, Class::BRANCH, 0);
    let (deliver, d, _) = issue(records, &home, &sender, Class::DELIVER, 0);
    let (provision, sp, _) = issue(records, &roles, &sender, Class::new(0x1000, 1).unwrap(), 0);
    let (target, st, _) = issue(records, &roles, &sender, Class::new(0x1000, 2).unwrap(), 0);
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    sender.reference().plan(&mut plan);
    receiver.reference().plan(&mut plan);
    let (from, to) = plan
        .acquire(Fast, |held| {
            (
                sender.reference().bind(held).unwrap(),
                receiver.reference().bind(held).unwrap(),
            )
        })
        .unwrap();
    let proof = to.proof();
    // Host Metal deliberately has no native execution context. Use its
    // actual unoccupied identity to check the live-target refusal separately.
    let units = Units::new(
        resident(Stacks::<1>::new()),
        resident([UnitRecord::EMPTY]),
        unused,
    );
    let unit = units.vacant().unwrap();
    let units = resident(UnitPool::new(units, KernelProfile::Direct));
    let p = Provider::<1, 1, 1>::new(
        units,
        &receiver,
        Roles {
            receive,
            branch,
            deliver,
        },
        None,
        None,
        Some(Opening {
            domain: Domain::Cage,
            provision,
            target,
            unit,
            issuer: resident(cage()),
            slot: resident(RouteSlot::new()),
            records: grants.supply,
        }),
    )
    .unwrap();
    let namespace = p.routes(Domain::Cage).supply.namespace();
    let run = |words: &[u64], role: Role, operand: Operand, seq| {
        let command = Command::capture(CAGE, words).unwrap();
        let (cage, binding) = if role == r {
            (receiver.reference(), proof)
        } else {
            (sender.reference(), from.proof())
        };
        let mut work = TurnWorkspace::<48>::new();
        let mut pins = [const { None }; 16];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.include(&units.state);
        p.owner.plan(&mut plan);
        plan.include(&p.receives);
        p.authority(command).0.plan_role(&mut plan);
        role.plan(&mut plan).unwrap();
        p.roles.branch.plan_role(&mut plan);
        b.plan_authority(&mut plan).unwrap();
        p.plan_open(Domain::Cage, &mut plan).unwrap();
        sp.plan_authority(&mut plan).unwrap();
        st.plan_authority(&mut plan).unwrap();
        plan.acquire(Fast, |held| {
            if let (Command::Open(_, _, address), Operand::Pair(provision, target)) =
                (command, operand)
            {
                assert!(matches!(
                    p.live_target(held, Domain::Cage),
                    Err(Rejection::Stale)
                ));
                p.roles
                    .deliver
                    .role_held(held, role, Class::DELIVER)
                    .map_err(reject_cage)?;
                let key = RequestKey {
                    route: [1, namespace],
                    sequence: seq,
                };
                assert!(matches!(
                    p.open_held(
                        held,
                        Domain::Cage,
                        key,
                        unit.binding(),
                        address.key,
                        provision,
                        target,
                        (from.proof(), false)
                    ),
                    Err(Rejection::Denied)
                ));
                return p.open_held(
                    held,
                    Domain::Cage,
                    key,
                    unit.binding(),
                    address.key,
                    provision,
                    target,
                    (proof, false),
                );
            }
            p.apply(
                held,
                Domain::Cage,
                cage,
                binding,
                unit.binding(),
                RequestKey {
                    route: [1, namespace],
                    sequence: seq,
                },
                command,
                role,
                operand,
                None,
            )
        })
        .unwrap()
    };
    let reserve = [
        1,
        0,
        1,
        2,
        2,
        1,
        namespace,
        CAGE,
        1 << 16,
        OPEN,
        8,
        0,
        2,
        2,
        0,
        3,
        0x1000,
        4,
        0,
        2,
        1,
        3,
        0x1000,
        11,
        0,
    ];
    for i in [14, 20, 23, 24] {
        let mut wrong = reserve;
        wrong[i] ^= 1;
        assert!(Command::capture(CAGE, &wrong).is_err());
    }
    let mut wrong = reserve;
    wrong[6] = namespace + 1;
    assert_eq!(
        run(&wrong, r, Operand::Role(b), 1).err(),
        Some(Rejection::Denied)
    );
    assert!(matches!(
        run(&reserve, r, Operand::Role(b), 2),
        Ok(Decision::Word(1))
    ));
    let open = [OPEN, 0, 1, 2, 1, 3, 1];
    assert_eq!(
        run(&open, d, Operand::Pair(sp, st), 7).err(),
        Some(Rejection::Denied)
    );
    assert_eq!(
        run(&open, d, Operand::Pair(st, sp), 8).err(),
        Some(Rejection::Denied)
    );
    assert!(p.take_opened().unwrap().is_none());
    let read = || run(&[6, 0, 1, 1], r, Operand::None, 4);
    assert!(matches!(read(),Ok(Decision::Body(v)) if v.words()==[1,0]));
    let Ok(Decision::Pair(id)) = run(&open, d, Operand::Pair(sp, st), 8) else {
        panic!()
    };
    let access = p.take_opened().unwrap().unwrap();
    assert_eq!(access.id().words(), id);
    assert!(p.take_opened().unwrap().is_none());
    let Ok(Decision::Body(body)) = read() else {
        panic!()
    };
    assert_eq!(body.words()[..3], [2, 24, 2]);
    let words = &body.words()[3..];
    assert_ne!(words[0], words[1]);
    assert!(matches!(
        run(&[7, 0, 1, 1], r, Operand::None, 5),
        Ok(Decision::Done)
    ));
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    p.owner.plan(&mut plan);
    plan.acquire(Fast, |held| {
        for &word in words {
            let h = p
                .owner
                .wire_handle(held, Handle::from_word(word).unwrap(), Some(proof))
                .unwrap();
            p.owner.holding::<Grant>(held, h, Some(proof)).unwrap();
        }
    })
    .unwrap();
}
