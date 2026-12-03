use super::*;
use std::boxed::Box;

type Material = Box<u64>;
type TestRecords = Records<u8, Material, Option<Material>>;

fn records<const N: usize>() -> (TestRecords, *const u64) {
    let material = Box::new(73);
    let address = core::ptr::from_ref(&*material);
    let storage = Box::leak(Box::new([const { Record::EMPTY }; N]));
    (Records::initialize(Some(material), storage), address)
}

fn reserve(records: &mut TestRecords) -> Result<Reservation<Material>, Error> {
    records.reserve_with(|supply| supply.take().ok_or(Error::Capacity))
}

#[test]
fn failed_claim_and_cancel_preserve_the_exact_identity_and_material() {
    let (mut units, address) = records::<2>();
    let first = units.vacant().unwrap();
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(preparation.id, first);
    let second = units.vacant().unwrap();
    assert_eq!(reserve(&mut units).err(), Some(Error::Capacity));
    assert_eq!(units.vacant(), Ok(second));
    units.cancel_with(preparation, |supply, material| {
        assert_eq!(core::ptr::from_ref(&*material), address);
        assert!(supply.replace(material).is_none());
    });
    assert_eq!(units.vacant(), Ok(first));
    let preparation = reserve(&mut units).unwrap();
    assert_eq!(preparation.id, first);
    units.check_origin(Origin::default()).unwrap();
    let id = units.commit_reserved(preparation, 9, Origin::default());
    assert_eq!(id, first);
    assert_eq!(units.lifecycle(id), Ok(Lifecycle::Live));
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
    assert_eq!(units.reap(id), Ok(End::Cancelled));
    assert_eq!(units.lifecycle(id), Err(Error::Gone));
    let next = units.vacant().unwrap();
    assert_ne!(next, id);
    assert_eq!(next.slot(), id.slot());
}

#[test]
fn the_same_pool_retains_ended_records_for_inspect_grants() {
    use crate::{
        basis::{pend::DirectSlot, unit::UnitRights},
        metal::sync::treaty::TurnMode,
    };
    let (mut units, _) = records::<2>();
    let preparation = reserve(&mut units).unwrap();
    units.check_origin(Origin::default()).unwrap();
    let id = units.commit_reserved(preparation, 9, Origin::default());
    let pool = Pool::new(units, KernelProfile::Direct);
    assert!(pool.profile() == KernelProfile::Direct);
    let root = Box::leak(Box::new(DirectSlot::new()));
    let (grant, revoker) = pool
        .issue_permit(id, UnitRights::INSPECT, root, TurnMode::Slow)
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
    assert_eq!(pool.reap(id), Err(Error::Inspected));
    grant.release().unwrap();
    assert_eq!(pool.reap(id), Ok(End::Returned { value: 5 }));
    root.reclaim(revoker.branch_id(), TurnMode::Slow).unwrap();
}

#[test]
fn accepted_completion_retains_record_after_last_external_grant() {
    use crate::{
        basis::{
            pend::{DirectSlot, HOLDING_TURNS},
            sign::{CompletionWait, UnitObservation, UnitWaitOutcome},
            unit::UnitRights,
        },
        metal::sync::treaty::{TurnMode, TurnWorkspace},
    };

    let (mut units, _) = records::<2>();
    let preparation = reserve(&mut units).unwrap();
    let id = units.commit_reserved(preparation, 19, Origin::default());
    let pool = Pool::new(units, KernelProfile::Direct);
    let root = Box::leak(Box::new(DirectSlot::new()));
    let (grant, revoker) = pool
        .issue_permit(id, UnitRights::INSPECT, root, TurnMode::Slow)
        .unwrap();
    let wait = CompletionWait::<u8>::new();
    let mut work = TurnWorkspace::<{ HOLDING_TURNS + 2 }>::new();
    let mut plan = work.plan();
    plan.insert(&pool.state).unwrap();
    plan.insert(&wait.state).unwrap();
    grant.plan(&mut plan).unwrap();
    let original = plan
        .acquire(TurnMode::Slow, |held| {
            let position = held
                .access(&pool.state)
                .unwrap()
                .prepare_observation(id)
                .unwrap();
            let identity = held.access(&wait.state).unwrap().prepare(position).unwrap();
            let registration = grant.register_use(held, identity.use_target()).unwrap();
            held.access(&wait.state).unwrap().arm(identity, 7);
            let original = UnitObservation {
                wait: identity,
                grant: registration,
            };
            held.access(&pool.state)
                .unwrap()
                .install_observation(id, original);
            original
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
    assert_eq!(pool.reap(id), Err(Error::Inspected));

    let mut work = TurnWorkspace::<3>::new();
    let mut plan = work.plan();
    plan.insert(&pool.state).unwrap();
    plan.insert(&wait.state).unwrap();
    original.grant.plan_branch(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        let units = held.access(&pool.state).unwrap();
        assert!(units.unit_observation(id, original.wait) == Ok(original));
        let wait = held.access(&wait.state).unwrap();
        assert_eq!(wait.original(original.wait), Some((7, None)));
        assert_eq!(
            wait.resolve(original.wait, UnitWaitOutcome::Event),
            UnitWaitOutcome::Event
        );
        wait.retire(original.wait);
        original.grant.unregister(held).unwrap();
        held.access(&pool.state)
            .unwrap()
            .remove_observation(id, original);
    })
    .unwrap();
    assert_eq!(pool.reap(id), Ok(End::Cancelled));
    root.reclaim(revoker.branch_id(), TurnMode::Slow).unwrap();
}

/// Actual logical identities for Room tests; no native execution material or receipt.
pub(crate) fn room_units<const N: usize>() -> (Pool<(), (), ()>, [UnitId; N]) {
    let storage = Box::leak(Box::new([const { Record::EMPTY }; N]));
    let mut units = Records::initialize((), storage);
    let ids = core::array::from_fn(|_| {
        let preparation = units.reserve_with(|_| Ok(())).unwrap();
        units.commit_reserved(preparation, (), Origin::default())
    });
    (Pool::new(units, KernelProfile::Direct), ids)
}
