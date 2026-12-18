use super::*;
use crate as limen_server;
use crate::basis::unit::{End, Lifecycle, Origin};
use std::boxed::Box;

#[path = "roots.rs"]
mod unit_roots;

type Material = Box<u64>;
type TestRecords = PoolState<u8, Material, Option<Material>>;

fn records<const N: usize>() -> (TestRecords, *const u64) {
    let material = Box::new(73);
    let address = core::ptr::from_ref(&*material);
    let storage = Box::leak(Box::new([const { Record::EMPTY }; N]));
    (PoolState::initialize(Some(material), storage), address)
}

fn publish<B: 'static, M: 'static, S>(
    pool: &Pool<B, M, S>,
    unit: UnitId,
) -> crate::basis::unit::PublishedUnit {
    use crate::{
        basis::cage::{CageStorage, ObjectSlot},
        utils::sync::treaty::TurnMode,
    };
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    pool.publish_in(
        unit,
        home.directory(),
        Box::leak(Box::new(ObjectSlot::new())),
        TurnMode::Slow,
    )
    .unwrap()
}

fn reserve(records: &mut TestRecords) -> Result<Reservation<Material>, Error> {
    records.reserve_with(|supply| supply.take().ok_or(Error::Capacity))
}

#[test]
fn failed_claim_preserves_identity_and_cancel_consumes_it_and_returns_material() {
    let (mut units, address) = records::<2>();
    let first = units.vacant().unwrap();
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(preparation.id(), first);
    let second = units.vacant().unwrap();
    assert_eq!(reserve(&mut units).err(), Some(Error::Capacity));
    assert_eq!(units.vacant(), Ok(second));
    units.cancel_with(preparation, |supply, material| {
        assert_eq!(core::ptr::from_ref(&*material), address);
        assert!(supply.replace(material).is_none());
    });
    let next = units.vacant().unwrap();
    assert_eq!(next.slot(), first.slot());
    assert_eq!(
        first.0.generation().checked_add(1),
        Some(next.0.generation())
    );
    assert_eq!(units.lifecycle(first), Err(Error::Gone));
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(preparation.id(), next);
    units.check_origin(Origin::default()).unwrap();
    let id = units.commit_reserved(preparation, 9, Origin::default());
    assert_eq!(id, next);
    assert_eq!(units.lifecycle(first), Err(Error::Gone));
    assert_eq!(units.lifecycle(id), Ok(Lifecycle::Living));
    assert_eq!(
        units.finish_with(id, |_, _| panic!("early return")),
        Err(Error::NotEnding)
    );
    units.begin_end(id, End::Cancelled).unwrap();
    assert!(units.supply.is_none());
    assert_eq!(
        units.finish_with(id, |supply, material| {
            assert_eq!(core::ptr::from_ref(&*material), address);
            assert!(supply.replace(material).is_none());
        }),
        Ok(Some(9))
    );
    assert_eq!(
        units.finish_with(id, |_, _| panic!("double return")),
        Ok(None)
    );
    assert_eq!(units.reap(id, Custody::Pool), Ok(End::Cancelled));
    assert_eq!(units.lifecycle(id), Err(Error::Gone));
    let next = units.vacant().unwrap();
    assert_ne!(next, id);
    assert_eq!(next.slot(), id.slot());
}

#[test]
fn initial_inspect_matches_only_the_next_free_or_original_reserved_identity() {
    let (mut units, _) = records::<1>();
    let first = units.vacant().unwrap();
    assert_eq!(units.check_initial_inspect(first, 1), Ok(()));
    assert_eq!(units.check_initial_inspect(first, 5), Err(Error::Capacity));
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(preparation.id(), first);
    assert_eq!(units.check_initial_inspect(first, 1), Ok(()));
    assert_eq!(units.lifecycle(first), Err(Error::Gone));
    units.cancel_with(preparation, |supply, material| {
        assert!(supply.replace(material).is_none());
    });

    let next = units.vacant().unwrap();
    assert_ne!(next, first);
    assert_eq!(units.check_initial_inspect(first, 1), Err(Error::Gone));
    assert_eq!(units.check_initial_inspect(next, 1), Ok(()));
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(units.check_initial_inspect(first, 1), Err(Error::Gone));
    assert_eq!(units.check_initial_inspect(next, 1), Ok(()));
    let id = units.commit_reserved(preparation, 9, Origin::default());
    assert_eq!(id, next);
    assert_eq!(units.check_initial_inspect(id, 1), Err(Error::Gone));
}

#[test]
fn interleaved_reservations_keep_each_rows_prepaid_capacity_and_namespace() {
    use crate::basis::unit::{InspectionStorage, MemberStorage, ObserverStorage};

    let rows = Box::leak(Box::new([const { Record::<(), ()>::EMPTY }; 4]));
    assert!(
        rows[0]
            .supply_inspection(Box::leak(Box::new(InspectionStorage::<7>::new())))
            .is_ok()
    );
    assert!(
        rows[0]
            .supply_members(Box::leak(Box::new(MemberStorage::<2>::new())))
            .is_ok()
    );
    assert!(
        rows[0]
            .supply_observers(Box::leak(Box::new(ObserverStorage::<3>::new())))
            .is_ok()
    );
    assert!(
        rows[1]
            .supply_inspection(Box::leak(Box::new(InspectionStorage::<1>::new())))
            .is_ok()
    );
    let mut pool = PoolState::initialize((), rows);
    let mut other = PoolState::initialize((), Box::leak(Box::new([Record::<(), ()>::EMPTY])));
    let foreign = other.reserve_with(|_| Ok(())).unwrap();
    let first = pool.reserve_with(|_| Ok(())).unwrap();
    let original = first.id();
    assert_eq!(foreign.id().index_key(), original.index_key());
    assert_eq!(
        pool.check_initial_inspect(foreign.id(), 1),
        Err(Error::Gone)
    );
    assert_eq!(other.check_initial_inspect(original, 1), Err(Error::Gone));
    other.cancel_with(foreign, |_, ()| {});
    let high = NonZeroU64::new(u64::from(u32::MAX) + 2).unwrap();
    pool.records.next_wide_issue(1, high);
    let second = pool.reserve_with(|_| Ok(())).unwrap();
    assert_eq!(second.id().0.generation(), high);
    pool.records.next_wide_issue(2, NonZeroU64::MAX);
    let terminal = pool.reserve_with(|_| Ok(())).unwrap();
    let tail = pool.vacant().unwrap();

    for (id, quota) in [
        (original, 7),
        (second.id(), 1),
        (terminal.id(), 4),
        (tail, 4),
    ] {
        assert_eq!(pool.check_initial_inspect(id, quota), Ok(()));
        assert_eq!(
            pool.check_initial_inspect(id, quota + 1),
            Err(Error::Capacity)
        );
        assert_eq!(pool.lifecycle(id), Err(Error::Gone));
        assert!(matches!(pool.prepaid(id), Err(Error::Gone)));
    }

    let retired = terminal.id();
    let old_second = second.id();
    pool.cancel_with(second, |_, ()| {});
    pool.cancel_with(terminal, |_, ()| {});
    pool.cancel_with(first, |_, ()| {});
    for stale in [original, old_second, retired, tail] {
        assert_eq!(pool.check_initial_inspect(stale, 1), Err(Error::Gone));
    }

    let reserved = pool.reserve_with(|_| Ok(())).unwrap();
    let parent = pool.commit_reserved(reserved, (), Origin::default());
    assert_eq!(parent.slot(), original.slot());
    assert_eq!(pool.check_initial_inspect(parent, 1), Err(Error::Gone));
    assert_eq!(
        pool.check_initial_inspect(pool.vacant().unwrap(), 2),
        Err(Error::Capacity)
    );
    let origin = Origin {
        creator: None,
        supervisor: Some(parent),
    };
    let children: [_; 2] = core::array::from_fn(|_| {
        pool.check_origin(origin).unwrap();
        let reserved = pool.reserve_with(|_| Ok(())).unwrap();
        pool.commit_reserved(reserved, (), origin)
    });
    assert_eq!(children[0].slot(), old_second.slot());
    assert_eq!(children[0].0.generation(), high.checked_add(1).unwrap());
    assert_eq!(children[1], tail);
    assert_eq!(pool.vacant(), Err(Error::Capacity));
    assert_eq!(pool.check_origin(origin), Err(Error::Capacity));
    pool.begin_end(parent, End::Cancelled).unwrap();
    pool.finish_with(parent, |_, ()| {}).unwrap();
    assert_eq!(
        pool.reap(parent, Custody::Pool),
        Err(Error::MembersRemaining)
    );
    for child in children {
        pool.begin_end(child, End::Cancelled).unwrap();
        pool.finish_with(child, |_, ()| {}).unwrap();
        pool.reap(child, Custody::Pool).unwrap();
    }
    pool.reap(parent, Custody::Pool).unwrap();
    let next = pool.vacant().unwrap();
    assert_eq!(next.slot(), parent.slot());
    assert_eq!(pool.check_initial_inspect(next, 7), Ok(()));
    assert_eq!(pool.check_initial_inspect(next, 8), Err(Error::Capacity));
    assert_eq!(pool.lifecycle(parent), Err(Error::Gone));
    assert_eq!(pool.check_initial_inspect(retired, 1), Err(Error::Gone));
}

#[test]
fn cancelling_final_generation_returns_material_and_permanently_retires_slot() {
    let (mut units, address) = records::<1>();
    units.records.next_wide_issue(0, NonZeroU64::MAX);
    let last = units.vacant().unwrap();
    assert_eq!(last.0.generation().get(), u64::MAX);
    assert_eq!(units.check_initial_inspect(last, 1), Ok(()));
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(units.check_initial_inspect(last, 1), Ok(()));
    assert_eq!(units.lifecycle(last), Err(Error::Gone));
    assert_eq!(units.vacant(), Err(Error::Capacity));
    units.cancel_with(preparation, |supply, material| {
        assert_eq!(core::ptr::from_ref(&*material), address);
        assert!(supply.replace(material).is_none());
    });
    assert!(units.records.is_empty());
    assert!(units.records.published_at(0).is_none());
    assert_eq!(units.vacant(), Err(Error::IdentityExhausted));
    assert_eq!(reserve(&mut units).err(), Some(Error::IdentityExhausted));
    assert_eq!(units.check_initial_inspect(last, 1), Err(Error::Gone));
    assert_eq!(units.lifecycle(last), Err(Error::Gone));
    assert!(units.supply.is_some());
}

#[test]
fn final_generation_can_be_published_and_settled_before_permanent_retirement() {
    let (mut units, address) = records::<1>();
    units.records.next_wide_issue(0, NonZeroU64::MAX);
    let preparation = reserve(&mut units).unwrap();
    let id = preparation.id();
    assert_eq!(id.0.generation().get(), u64::MAX);
    assert_eq!(units.check_initial_inspect(id, 1), Ok(()));
    assert_eq!(units.commit_reserved(preparation, 9, Origin::default()), id);
    units.begin_end(id, End::Cancelled).unwrap();
    assert_eq!(
        units.finish_with(id, |supply, material| {
            assert_eq!(core::ptr::from_ref(&*material), address);
            assert!(supply.replace(material).is_none());
        }),
        Ok(Some(9))
    );
    assert_eq!(units.lifecycle(id), Ok(Lifecycle::Ended(End::Cancelled)));
    assert_eq!(units.vacant(), Err(Error::Capacity));
    assert_eq!(units.reap(id, Custody::Pool), Ok(End::Cancelled));
    assert_eq!(units.lifecycle(id), Err(Error::Gone));
    assert_eq!(units.reap(id, Custody::Pool), Err(Error::Gone));
    assert_eq!(units.vacant(), Err(Error::IdentityExhausted));
    assert!(units.supply.is_some());
}

#[test]
fn the_same_pool_retains_ended_records_for_inspect_grants() {
    crate::utils::sync::local::supply::<8>();
    let funding = crate::utils::allocator::fund_pend_pool();
    use crate::{
        basis::{
            pend::{self, HoldingSlot, RootSupply},
            unit::{PermitError, UnitRights},
        },
        utils::{allocator::treaty::pool, sync::treaty::TurnMode},
    };
    let (mut units, _) = records::<2>();
    let preparation = reserve(&mut units).unwrap();
    units.check_origin(Origin::default()).unwrap();
    let id = units.commit_reserved(preparation, 9, Origin::default());
    let pool = Pool::new(units, KernelProfile::Direct);
    assert!(pool.profile() == KernelProfile::Direct);
    let root = Box::leak(Box::new(HoldingSlot::new()));
    let published = publish(&pool, id);
    assert_eq!(pool.reap(id), Err(Error::NotEnded));
    let capacity = funding.records.capacity().unwrap().free;
    let mut reservations = std::vec::Vec::new();
    for _ in 0..capacity {
        let mut reservation = None;
        funding.records.reserve(&mut reservation).unwrap();
        reservations.push(reservation.unwrap());
    }
    assert!(matches!(
        published.issue_permit(
            &pool,
            UnitRights::INSPECT,
            RootSupply::new(funding.supply, root),
            TurnMode::Slow,
        ),
        Err(PermitError::Pend(pend::Error::Pool(pool::Error::Full)))
    ));
    for reservation in reservations {
        reservation.cancel().ok().unwrap();
    }
    assert_eq!(funding.records.capacity().unwrap().free, capacity);
    let (grant, revoker) = published
        .issue_permit(
            &pool,
            UnitRights::INSPECT,
            RootSupply::new(funding.supply, root),
            TurnMode::Slow,
        )
        .unwrap();
    pool.state
        .acquire(|units| {
            units.begin_end(id, End::Returned { value: 5 }).unwrap();
            units
                .finish_with(id, |supply, material| {
                    assert!(supply.replace(material).is_none());
                })
                .unwrap();
        })
        .unwrap();
    assert_eq!(
        pool.lifecycle(id),
        Ok(Lifecycle::Ended(End::Returned { value: 5 }))
    );
    assert_eq!(pool.reap(id), Err(Error::Custody));
    assert_eq!(published.reap(&pool, TurnMode::Slow), Err(Error::Inspected));
    grant.release().unwrap();
    assert_eq!(pool.reap(id), Err(Error::Custody));
    assert_eq!(
        published.reap(&pool, TurnMode::Slow),
        Ok(End::Returned { value: 5 })
    );
    unit_roots::discover(&published, funding.supply, revoker.pend_id())
        .reclaim(TurnMode::Slow)
        .unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity);
    funding.finish();
}

#[test]
fn accepted_completion_retains_record_after_last_external_grant() {
    crate::utils::sync::local::supply::<8>();
    let funding = crate::utils::allocator::fund_pend_pool();
    use crate::{
        basis::{
            pend::{HOLDING_PINS, HOLDING_TURNS, HoldingSlot, RootSupply, UseTarget},
            sign::{Member, Tocks, WaitSetId},
            unit::{Observation, ObservationLocator, UnitRights},
        },
        utils::{
            identity::treaty::Generation,
            sync::treaty::{TurnMode, TurnWorkspace},
        },
    };

    let (mut units, _) = records::<2>();
    let preparation = reserve(&mut units).unwrap();
    let id = units.commit_reserved(preparation, 19, Origin::default());
    let pool = Pool::new(units, KernelProfile::Direct);
    let root = Box::leak(Box::new(HoldingSlot::new()));
    let published = publish(&pool, id);
    let (grant, revoker) = published
        .issue_permit(
            &pool,
            UnitRights::INSPECT,
            RootSupply::new(funding.supply, root),
            TurnMode::Slow,
        )
        .unwrap();
    let wait = Tocks::<_, 1>::new().arm(WaitSetId(1), 7).unwrap();
    let member = Member { wait, index: 0 };
    let mut work = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    plan.insert(&pool.state).unwrap();
    grant.plan(&mut plan).unwrap();
    let (position, original) = plan
        .acquire(TurnMode::Slow, |held| {
            let slot = held
                .access(&pool.state)
                .unwrap()
                .prepare_observation(id)
                .unwrap();
            let target = UseTarget::new::<Member>(19, Generation::FIRST, slot, Generation::FIRST);
            let prepared = grant.prepare_use(held, target).unwrap();
            let grant = prepared.publish(held);
            let locator = ObservationLocator {
                member,
                grant: grant.locator(),
            };
            held.access(&pool.state).unwrap().install_observation(
                id,
                slot,
                Observation { member, grant },
            );
            (slot, locator)
        })
        .unwrap();

    pool.state
        .acquire(|units| {
            units.begin_end(id, End::Cancelled).unwrap();
            units
                .finish_with(id, |supply, material| {
                    assert!(supply.replace(material).is_none());
                })
                .unwrap();
        })
        .unwrap();
    grant.release().unwrap();
    assert_eq!(published.reap(&pool, TurnMode::Slow), Err(Error::Inspected));

    let mut work = TurnWorkspace::<3>::new();
    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    plan.insert(&pool.state).unwrap();
    original.grant.plan_retirement(&mut plan).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        let units = held.access(&pool.state).unwrap();
        let other = Member { index: 1, ..member };
        assert!(matches!(
            units.unit_observation(id, position, other),
            Err(Error::Gone)
        ));
        assert!(units.unit_observation(id, position, member) == Ok(original));
        original.grant.unregister(held).unwrap();
        let units = held.access(&pool.state).unwrap();
        units.remove_observation(id, position, original);
        assert!(matches!(
            units.unit_observation(id, position, member),
            Err(Error::Gone)
        ));
        assert_eq!(units.prepare_observation(id), Ok(position));
    })
    .unwrap();
    assert_eq!(published.reap(&pool, TurnMode::Slow), Ok(End::Cancelled));
    unit_roots::discover(&published, funding.supply, revoker.pend_id())
        .reclaim(TurnMode::Slow)
        .unwrap();
    funding.finish();
}

/// Actual logical identities for Room tests; no native execution material or receipt.
pub(crate) fn room_units<const N: usize>() -> (Pool<(), (), ()>, [UnitId; N]) {
    let storage = Box::leak(Box::new([const { Record::EMPTY }; N]));
    let mut units = PoolState::initialize((), storage);
    let ids = core::array::from_fn(|_| {
        let preparation = units.reserve_with(|_| Ok(())).unwrap();
        units.commit_reserved(preparation, (), Origin::default())
    });
    (Pool::new(units, KernelProfile::Direct), ids)
}

#[test]
fn fault_end_retains_its_binding_until_settlement_and_hides_kernel_addresses() {
    use crate::basis::unit::{ExecutionCause, ExecutionFault, FaultReason};

    let (mut units, _) = records::<1>();
    let preparation = reserve(&mut units).unwrap();
    let unit = units.commit_reserved(preparation, 9, Origin::default());
    let fault = ExecutionFault::kernel_page(FaultReason::NoRecoveryPath);
    assert_eq!(fault.instruction, None);
    assert_eq!(fault.cause, ExecutionCause::Page);
    assert_eq!(units.ending_binding(unit), Err(Error::NotEnding));
    assert_eq!(units.live_binding(unit).map(|b| *b), Ok(9));
    units.begin_end(unit, End::Faulted(fault)).unwrap();
    assert_eq!(units.live_binding(unit), Err(Error::NotLive));
    assert_eq!(units.ending_binding(unit).map(|b| *b), Ok(9));
    assert_eq!(units.begin_end(unit, End::Cancelled), Err(Error::NotLive));
    assert_eq!(
        units.finish_with(unit, |supply, material| *supply = Some(material)),
        Ok(Some(9))
    );
    assert_eq!(units.ending_binding(unit), Err(Error::NotEnding));
    assert_eq!(units.reap(unit, Custody::Pool), Ok(End::Faulted(fault)));
}

#[test]
fn inspect_grant_observes_only_the_settled_fault_of_its_unit() {
    crate::utils::sync::local::supply::<8>();
    let funding = crate::utils::allocator::fund_pend_pool();
    use crate::{
        basis::{
            pend::{self, HoldingSlot, RootSupply},
            unit::{ExecutionFault, FaultReason, UnitRights},
        },
        cross::{
            holding::SourceError,
            inspection as execution,
            inspection::{Inspection, ObservedEnd, inspect_with_permit},
        },
        utils::sync::treaty::TurnMode::Slow,
    };

    let (mut records, _) = records::<1>();
    let reservation = reserve(&mut records).unwrap();
    let unit = records.commit_reserved(reservation, 9, Origin::default());
    let units = Pool::new(records, KernelProfile::Direct);
    let published = publish(&units, unit);
    let (inspect, revoker) = published
        .issue_permit(
            &units,
            UnitRights::INSPECT,
            RootSupply::new(funding.supply, Box::leak(Box::new(HoldingSlot::new()))),
            Slow,
        )
        .unwrap();
    let (stop, _) = published
        .issue_permit(
            &units,
            UnitRights::STOP,
            RootSupply::new(funding.supply, Box::leak(Box::new(HoldingSlot::new()))),
            Slow,
        )
        .unwrap();
    assert_eq!(
        inspect_with_permit(&units, stop, Slow),
        Err(execution::Error::Denied)
    );
    assert_eq!(
        inspect_with_permit(&units, inspect, Slow),
        Ok(Inspection::Live)
    );
    let fault = ExecutionFault::kernel_page(FaultReason::TimedOut);
    units
        .state
        .acquire(|records| records.begin_end(unit, End::Faulted(fault)))
        .unwrap()
        .unwrap();
    assert_eq!(
        inspect_with_permit(&units, inspect, Slow),
        Ok(Inspection::Ending)
    );
    units
        .state
        .acquire(|records| {
            records.finish_with(unit, |supply, material| {
                assert!(supply.replace(material).is_none())
            })
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        inspect_with_permit(&units, inspect, Slow),
        Ok(Inspection::Ended(ObservedEnd::Faulted(fault)))
    );
    revoker.revoke().unwrap();
    assert_eq!(
        inspect_with_permit(&units, inspect, Slow),
        Err(execution::Error::Source(SourceError::Pend(
            pend::Error::Revoked
        )))
    );
    inspect.release().unwrap();
    stop.release().unwrap();
    for holding in [inspect, stop] {
        unit_roots::discover(&published, funding.supply, holding.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    funding.finish();
}

#[test]
fn closing_the_outer_cage_after_preflight_preserves_unpublished_unit_material() {
    use crate::basis::{
        cage::{self, CageStorage, ObjectSlot},
        pend,
        unit::{
            UnitRights,
            founding::{IssueError, UnitGrant, UnitIssues, UnitReceivers},
        },
    };
    use crate::utils::{
        allocator::{treaty::pool, with_pend_pool},
        sync::{
            local,
            treaty::{TurnMode, TurnWorkspace},
        },
    };

    std::thread::spawn(|| {
        local::supply::<8>();
        with_pend_pool(|supply, material| {
            let outer = Box::leak(Box::new(CageStorage::new())).create().unwrap();
            let child = outer
                .directory()
                .publish_cage(
                    Box::leak(Box::new(CageStorage::new())),
                    Box::leak(Box::new(ObjectSlot::new())),
                    TurnMode::Slow,
                )
                .unwrap();
            let recipient = Box::leak(Box::new(CageStorage::new())).create().unwrap();
            let receivers =
                UnitReceivers::reserve(&recipient, &[UnitRights::STOP, UnitRights::SUBMIT])
                    .unwrap();
            let grants = [
                UnitGrant::new(&recipient, receivers, 0).unwrap(),
                UnitGrant::new(&recipient, receivers, 1).unwrap(),
            ];
            let object = Box::leak(Box::new(ObjectSlot::new()));
            let issues =
                UnitIssues::new(child.directory().unwrap(), object, supply, grants).unwrap();
            let free = material.capacity().unwrap().free;
            assert!(free >= 2);
            let mut reserved = std::vec::Vec::new();
            for _ in 1..free {
                let mut claim = None;
                material.reserve(&mut claim).unwrap();
                reserved.push(claim.unwrap());
            }
            let mut work = TurnWorkspace::<8>::new();
            let mut plan = work.plan();
            issues.plan(&mut plan);
            assert_eq!(
                plan.acquire(TurnMode::Slow, |held| issues.check(held))
                    .unwrap(),
                Err(IssueError::Pend(pend::Error::Pool(pool::Error::Full)))
            );
            assert_eq!(material.capacity().unwrap().free, 1);
            assert_eq!(
                recipient.receipts().initial_result(receivers.receipt()),
                Ok(None)
            );
            for claim in reserved {
                claim.cancel().ok().unwrap();
            }
            assert_eq!(material.capacity().unwrap().free, free);
            let (records, _) = records::<1>();
            let pool = Pool::new(records, KernelProfile::Direct);
            let mut work = TurnWorkspace::<8>::new();
            let mut plan = work.plan();
            issues.plan(&mut plan);
            let mut consumed = false;
            plan.acquire(TurnMode::Slow, |held| {
                issues.check(held).unwrap();
                std::thread::scope(|s| s.spawn(|| outer.begin_close()).join().unwrap()).unwrap();
                let result = issues.publish_with(held, &pool, |_| {
                    consumed = true;
                    Err::<(UnitId, ()), _>(cage::Error::Pending)
                });
                assert!(matches!(
                    result,
                    Err(cage::Error::Pend(pend::Error::DistributionClosed))
                ));
            })
            .unwrap();
            assert!(!consumed);
            assert!(object.returned().unwrap().is_none());
            recipient.receipts().cancel(receivers.receipt()).unwrap();
            assert_eq!(material.capacity().unwrap().free, free);
        });
    })
    .join()
    .unwrap();
}

#[test]
fn pooled_founding_grant_admits_real_unit_operations_until_revoked() {
    use crate::{
        basis::{
            cage::{self, CageStorage, ObjectProgress, ObjectSlot},
            pend::{self, RecordCursor, RecordDiscovery},
            unit::{
                UnitRights,
                founding::{IssueError, UnitGrant, UnitIssues, UnitReceivers, UnitRevocationSlot},
            },
        },
        cross::{
            holding::{CageSource, SourceError, unit::share_permit_to_cage},
            inspection as execution,
            inspection::{Inspection, inspect_with_permit},
        },
        utils::{
            allocator::with_pend_pool,
            sync::{
                local,
                treaty::{TurnMode::Slow, TurnWorkspace},
            },
        },
    };

    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let owner = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let peer = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let object = Box::leak(Box::new(ObjectSlot::new()));
        let issuer = Box::leak(Box::new(UnitRevocationSlot::new()));
        let receive = UnitReceivers::reserve(&owner, &[UnitRights::INSPECT]).unwrap();
        let (_, stale) = UnitGrant::revocable(issuer, &owner, receive, 0).unwrap();
        let (grant, revocation) = UnitGrant::revocable(issuer, &owner, receive, 0).unwrap();
        assert_eq!(
            revocation.take().err(),
            Some(IssueError::ReceiptUnavailable)
        );
        let issues = UnitIssues::new(owner.directory(), object, supply, [grant]).unwrap();
        let (mut records, _) = records::<1>();
        let reservation = reserve(&mut records).unwrap();
        let candidate = reservation.id();
        let units = Pool::new(records, KernelProfile::Direct);
        let capacity = material.capacity().unwrap().free;
        let mut work = TurnWorkspace::<8>::new();
        let mut plan = work.plan();
        plan.insert(&units.state).unwrap();
        issues.plan(&mut plan);
        let (unit, (), publication) = plan
            .acquire(Slow, |held| {
                issues.check(held).unwrap();
                issues.check_capacity(held, &units, candidate).unwrap();
                issues.publish_with(held, &units, |held| {
                    let state = held.access(&units.state).unwrap();
                    state.check_origin(Origin::default()).unwrap();
                    Ok::<_, cage::Error>((
                        state.commit_reserved(reservation, 9, Origin::default()),
                        (),
                    ))
                })
            })
            .unwrap()
            .unwrap();
        assert_eq!(unit, candidate);
        assert_eq!(material.capacity().unwrap().free, capacity - 1);

        let original = owner
            .receipts()
            .initial_result(receive.receipt())
            .unwrap()
            .unwrap()
            .as_slice()[0];
        let source = CageSource::from_owner(&owner);
        let peer_source = CageSource::from_owner(&peer);
        assert_eq!(
            inspect_with_permit(&units, (source, original), Slow),
            Ok(Inspection::Live)
        );
        let target = peer.reserve().unwrap();
        let shared = share_permit_to_cage(&units, (source, original), &peer, target, Slow).unwrap();
        assert_eq!(material.capacity().unwrap().free, capacity - 1);
        assert_eq!(
            inspect_with_permit(&units, (peer_source, shared), Slow),
            Ok(Inspection::Live)
        );

        assert_eq!(stale.take().err(), Some(IssueError::ReceiptUnavailable));
        let receipts = UnitReceivers::reserve(&peer, &[UnitRights::INSPECT]).unwrap();
        assert_eq!(
            UnitGrant::revocable(issuer, &peer, receipts, 0).err(),
            Some(IssueError::ReceiptUnavailable)
        );
        peer.receipts().cancel(receipts.receipt()).unwrap();
        peer.receipts().forget(receipts.receipt()).unwrap();
        let sweep = revocation.take().unwrap().revoke().unwrap();
        assert_eq!(
            revocation.take().err(),
            Some(IssueError::ReceiptUnavailable)
        );
        for (source, handle) in [(source, original), (peer_source, shared)] {
            assert_eq!(
                inspect_with_permit(&units, (source, handle), Slow),
                Err(execution::Error::Source(SourceError::Pend(
                    pend::Error::Revoked
                )))
            );
            source.release(handle, Slow).unwrap();
        }
        owner.receipts().forget(receive.receipt()).unwrap();
        peer.receipts().forget(target).unwrap();

        units
            .state
            .acquire(|state| {
                state.begin_end(unit, End::Cancelled).unwrap();
                state
                    .finish_with(unit, |supply, material| *supply = Some(material))
                    .unwrap();
            })
            .unwrap();
        publication.object.revoke(Slow).unwrap();
        let mut detached = false;
        for _ in 0..32 {
            match publication.object.advance(Slow).unwrap() {
                ObjectProgress::Pending => {}
                ObjectProgress::Detached => {
                    detached = true;
                    break;
                }
                ObjectProgress::AwaitUse(_) => panic!("the grant has no registered use"),
            }
        }
        assert!(detached);
        let returned = object.returned().unwrap().unwrap();
        assert_eq!(returned.take().unwrap().reap(&units), Ok(End::Cancelled));
        let RecordDiscovery::Found(record) = returned
            .discover_root(supply, &mut RecordCursor::default(), 64)
            .unwrap()
        else {
            panic!("the exact retired root remains in the actual pool");
        };
        assert_eq!(record.pend_id(), sweep.pend_id());
        record.reclaim(Slow).unwrap();
        returned.retire(Slow).unwrap();
        assert_eq!(material.capacity().unwrap().free, capacity);
    });
}

#[test]
fn first_admission_keeps_its_exact_position_through_capacity_rejection() {
    use crate::basis::{
        room::{Admissions, Error as RoomError, Participants, Room},
        unit::{Affinity, FirstAdmission, KernelBinding},
    };
    use metal::processor::treaty::{DispatchIdentity, ProcessorId};
    let storage = Box::leak(Box::new([const { Record::EMPTY }; 2]));
    let mut units = PoolState::<KernelBinding<(), ()>, (), ()>::initialize((), storage);
    let major = ProcessorId::new(13);
    let peer = ProcessorId::new(1301);
    let first = Box::leak(Box::new(FirstAdmission::new()));
    let mut binding = KernelBinding::new((), None);
    binding.affinity = Affinity::Paired {
        original: major,
        peer,
    };
    binding.defer_first(first);
    let reserved = units.reserve_with(|_| Ok(())).unwrap();
    let user = units.commit_reserved(reserved, binding, Origin::default());
    let reserved = units.reserve_with(|_| Ok(())).unwrap();
    let other = units.commit_reserved(reserved, KernelBinding::new((), None), Origin::default());
    let mut room = Room::new(
        units.scope(),
        DispatchIdentity::of::<()>(&[]),
        2,
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    );
    let room = room.state.get_mut();
    let (input, _) = units.submission(other, None).unwrap().unwrap();
    room.admit(input).unwrap();
    assert!(units.submission(user, None).unwrap().is_none());
    assert!(
        units
            .submission(user, Some(&FirstAdmission::new()))
            .unwrap()
            .is_none()
    );
    let (input, _) = units.submission(user, Some(first)).unwrap().unwrap();
    assert!(
        matches!(input.placement().1,crate::basis::room::Processors::Qualified(a,Some(b)) if (a,b)==(major,peer))
    );
    assert_eq!(room.admit(input), Err(RoomError::Capacity));
    assert_eq!(first.decision(), None);
    room.cancel_ready(other).unwrap();
    let (input, _) = units.submission(user, Some(first)).unwrap().unwrap();
    let admission = room.admit(input).unwrap();
    assert_eq!(first.decision(), Some(admission.serial()));
    assert!(units.submission(user, Some(first)).unwrap().is_none());
}
