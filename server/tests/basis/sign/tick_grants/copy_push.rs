//! Copy capacity and head observations share the queue and its original grant.

use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::basis::copy::Queue;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use {
    limen_server::{
        basis::{
            copy::{self, CloseProgress, CopyWaits, Limits, Permit, QueueId, Rights},
            pend::{self, HoldingAccess, HoldingSlot, RootSupply},
            sign::{WaitOutcome, WaitResult},
            unit::UnitId,
        },
        cross::{
            holding::SourceError,
            park::{self as execution, Error, WaitSet, WaitSource},
        },
        utils::sync::treaty::{TurnLock, TurnMode::Slow},
    },
    metal::boot::treaty::write,
};

use super::{dispatch, finish, vacate};

use limen_server::basis::{cage::ObjectSlot, copy::QueueOwner};
static HOME: limen_server::basis::cage::CageStorage = limen_server::basis::cage::CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<2>> = ObjectSlot::new();
static QUEUE: Queue<2> = Queue::new();
static GRANT: HoldingSlot<Permit> = HoldingSlot::new();
static PRODUCER: HoldingSlot<Permit> = HoldingSlot::new();
static WAITS: CopyWaits<5> = CopyWaits::new();
static SET: WaitSet<1, 5> = WaitSet::new();
static INPUT: TurnLock<Option<(QueueId, HoldingAccess<Permit>)>> = TurnLock::new(None);
const LIMITS: Limits = Limits {
    message_bytes: 8,
    queued_bytes: 8,
};

fn push(length: usize) -> WaitSource<'static> {
    let (id, permit) = INPUT.acquire(|input| input.unwrap()).unwrap();
    WaitSource::CopyPush {
        queue: &QUEUE,
        id,
        waits: &WAITS,
        length,
        permit: permit.into(),
    }
}

fn rollback(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    let sources = core::array::from_fn::<_, 5, _>(|index| push(index + 1));
    assert_eq!(
        unsafe { current.wait_any(&SET, &sources) },
        Err(Error::Source(SourceError::Pend(pend::Error::Capacity)))
    );
    assert_eq!(current.occupancy(), Ok(original));
    70
}

fn writer(current: &mut Current) -> u64 {
    let (id, permit) = INPUT.acquire(|input| input.unwrap()).unwrap();
    let pull = WaitSource::Copy {
        queue: &QUEUE,
        id,
        waits: &WAITS,
        permit: permit.into(),
    };
    assert_eq!(
        unsafe { current.wait_any(&SET, &[pull, push(1)]) },
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(1)
        })
    );
    // A second producer has used the capacity while this Unit was leaving.
    assert_eq!(
        QUEUE.reserve(id, permit, 1, Slow),
        Err(copy::Error::Capacity)
    );
    71
}

fn revoked(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&SET, &[push(1)]) },
        Ok(WaitResult {
            outcome: WaitOutcome::Cancelled,
            source: Some(0)
        })
    );
    72
}

fn closed(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&SET, &[push(1)]) },
        Ok(WaitResult {
            outcome: WaitOutcome::SourceShut,
            source: Some(0)
        })
    );
    73
}

fn submit(runtime: &'static Resident, entry: fn(&mut Current) -> u64) -> UnitId {
    let unit = unsafe { limen_server::cross::founding::create(&runtime.units, entry) }.unwrap();
    admission::submit(&runtime.units, &runtime.room, unit).unwrap();
    unit
}

pub(super) fn check(runtime: &'static Resident) {
    let owner = QUEUE.create(LIMITS).unwrap();
    let home = HOME.create().unwrap();
    let (owner, both, revoke) = owner
        .publish_in(
            home.directory(),
            &OBJECT,
            Rights::PULL.union(Rights::PUSH),
            RootSupply::new(super::copy_material::supply(), &GRANT),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let id = owner.id();
    let (producer, _) = owner
        .issue(
            both,
            Rights::PUSH.union(Rights::DELETE),
            RootSupply::new(super::copy_material::supply(), &PRODUCER),
            Slow,
        )
        .unwrap();
    INPUT.acquire(|input| *input = Some((id, both))).unwrap();
    let held = QUEUE.reserve(id, producer, 8, Slow).unwrap();
    let service = || {
        execution::service_waits(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &SET,
            NonZeroUsize::new(5).unwrap(),
        )
        .unwrap()
    };

    let rejected = submit(runtime, rollback);
    finish(runtime, rejected, 70);
    assert_eq!(service().settled, 0);

    let unit = submit(runtime, writer);
    let leave = dispatch(runtime, unit);
    assert_eq!(service().settled, 0);
    QUEUE.cancel(held, producer).unwrap();
    let selected = service();
    assert_eq!(selected.settled, 0);
    assert!(selected.recheck);
    let consumed = QUEUE.reserve(id, producer, 8, Slow).unwrap();
    vacate(runtime, leave);
    assert_eq!(service().settled, 1);
    finish(runtime, unit, 71);

    let unit = submit(runtime, revoked);
    let leave = dispatch(runtime, unit);
    revoke.revoke().unwrap();
    assert!(service().recheck);
    both.release().unwrap();
    super::copy_material::reclaim(owner.publication(), revoke.pend_id(), Slow);
    vacate(runtime, leave);
    assert_eq!(service().settled, 1);
    finish(runtime, unit, 72);

    INPUT
        .acquire(|input| *input = Some((id, producer)))
        .unwrap();
    let unit = submit(runtime, closed);
    let leave = dispatch(runtime, unit);
    QUEUE.delete(id, producer, Slow).unwrap();
    QUEUE.cancel(consumed, producer).unwrap();
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert!(service().recheck);
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Retired));
    assert_ne!(QUEUE.create(LIMITS).unwrap().id(), id);
    vacate(runtime, leave);
    assert_eq!(service().settled, 1);
    finish(runtime, unit, 73);
    producer.release().unwrap();
    super::copy_material::reclaim(owner.publication(), producer.pend_id(), Slow);
    write("PASS sign-copy-push bytes=1 shared-grant=1 rollback=1 contention=1 revoke=1 reuse=1\n");
}
