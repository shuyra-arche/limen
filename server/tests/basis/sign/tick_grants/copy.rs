//! Real FIFO observations, revocation and the original native departure.

use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::basis::copy::Queue;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use {
    limen_server::{
        basis::{
            cage::CageStorage,
            copy::{
                CloseProgress, CopyWaits, Limits, Permit, PullOutcome, PullSlot, QueueId, Rights,
            },
            pend::{HoldingAccess, HoldingSlot, RootSupply},
            sign::WaitOutcome,
            unit::End,
        },
        cross::park::{self as execution, WaitSet, WaitSource},
        utils::sync::treaty::{TurnLock, TurnMode::Slow},
    },
    metal::boot::treaty::write,
};

use super::{dispatch, empty, finish, park, vacate};

static SET: WaitSet<2, 1> = WaitSet::new();
use limen_server::basis::{cage::ObjectSlot, copy::QueueOwner};
static HOME: limen_server::basis::cage::CageStorage = limen_server::basis::cage::CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<2>> = ObjectSlot::new();
static QUEUE: Queue<2> = Queue::new();
static WAITS: CopyWaits<2> = CopyWaits::new();
static GRANTS: [HoldingSlot<Permit>; 3] = [const { HoldingSlot::new() }; 3];
static CAGE: CageStorage = CageStorage::new();
static PULL: PullSlot = PullSlot::new();
static INPUT: TurnLock<Option<(QueueId, [HoldingAccess<Permit>; 2])>> = TurnLock::new(None);

fn observe(current: &mut Current, index: usize, expected: WaitOutcome) -> u64 {
    let (queue, authority) = INPUT.acquire(|input| input.unwrap()).unwrap();
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe {
            current.wait_any(
                &SET,
                &[WaitSource::Copy {
                    queue: &QUEUE,
                    id: queue,
                    waits: &WAITS,
                    permit: authority[index].into(),
                }],
            )
        }
        .map(|result| result.outcome),
        Ok(expected)
    );
    let resumed = current.occupancy().unwrap();
    assert_ne!(resumed, original);
    assert_eq!(resumed.admission(), original.admission());
    index as u64
}

fn revoked(current: &mut Current) -> u64 {
    observe(current, 0, WaitOutcome::Cancelled)
}
fn available(current: &mut Current) -> u64 {
    observe(current, 1, WaitOutcome::Event)
}
fn closed(current: &mut Current) -> u64 {
    observe(current, 1, WaitOutcome::SourceShut)
}

fn withdrawn(current: &mut Current) -> u64 {
    let (queue, authority) = INPUT.acquire(|input| input.unwrap()).unwrap();
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe {
            current.wait_any(
                &SET,
                &[WaitSource::Copy {
                    queue: &QUEUE,
                    id: queue,
                    waits: &WAITS,
                    permit: authority[1].into(),
                }],
            )
        }
        .map(|result| result.outcome),
        Ok(WaitOutcome::Cancelled)
    );
    assert_ne!(
        current.occupancy().unwrap().admission(),
        original.admission()
    );
    7
}

pub(super) fn check(runtime: &'static Resident) {
    let owner = QUEUE
        .create(Limits {
            message_bytes: 1,
            queued_bytes: 2,
        })
        .unwrap();
    let home = HOME.create().unwrap();
    let (owner, first_grant, revoke) = owner
        .publish_in(
            home.directory(),
            &OBJECT,
            Rights::PULL,
            RootSupply::new(super::copy_material::supply(), &GRANTS[0]),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let id = owner.id();
    let (second_grant, _) = owner
        .issue(
            first_grant,
            Rights::PULL,
            RootSupply::new(super::copy_material::supply(), &GRANTS[1]),
            Slow,
        )
        .unwrap();
    let (sender, _) = owner
        .issue(
            first_grant,
            Rights::PUSH.union(Rights::DELETE),
            RootSupply::new(super::copy_material::supply(), &GRANTS[2]),
            Slow,
        )
        .unwrap();
    INPUT
        .acquire(|input| *input = Some((id, [first_grant, second_grant])))
        .unwrap();
    let service = || {
        execution::service_waits(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &SET,
            NonZeroUsize::new(2).unwrap(),
        )
        .unwrap()
    };

    let first = unsafe { limen_server::cross::founding::create(&runtime.units, revoked) }.unwrap();
    let second =
        unsafe { limen_server::cross::founding::create(&runtime.units, available) }.unwrap();
    let head = QUEUE.reserve(id, sender, 1, Slow).unwrap();
    let later = QUEUE.reserve(id, sender, 1, Slow).unwrap();
    QUEUE.publish(later, sender, b"b", Slow).unwrap();
    park(runtime, second);
    assert_eq!(service().settled, 0);
    empty(runtime);

    admission::submit(&runtime.units, &runtime.room, first).unwrap();
    let original = dispatch(runtime, first);
    let message = QUEUE.publish(head, sender, b"a", Slow).unwrap();
    revoke.revoke().unwrap();
    let progress = service();
    assert_eq!(
        progress.settled, 1,
        "only the already departed Unit can settle"
    );
    assert!(progress.recheck);
    assert_eq!(
        occupancy_entry::enter(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            runtime.terminal,
        ),
        Err(OccupancyError::Busy)
    );
    vacate(runtime, original);
    assert_eq!(service().settled, 1);
    finish(runtime, second, 1);
    finish(runtime, first, 0);

    // Neither observation consumed the notification or acquired a Claim.
    let receiver = CAGE.create().unwrap();
    for (expected, value) in [(Some(message), b"a"), (None, b"b")] {
        let target = receiver.reserve_bytes(id, 1).unwrap();
        let key = QUEUE
            .claim(id, second_grant, &receiver, target, &PULL, Slow)
            .unwrap();
        let PullOutcome::Delivered(result) = QUEUE.receive(key, Slow).unwrap() else {
            panic!("missing original FIFO result")
        };
        if let Some(expected) = expected {
            assert_eq!(result.message, expected);
        }
        assert_eq!(
            receiver
                .receipts()
                .bytes_result(target)
                .unwrap()
                .unwrap()
                .as_slice(),
            value
        );
        receiver.receipts().forget(target).unwrap();
        key.forget().unwrap();
    }

    let unit = unsafe { limen_server::cross::founding::create(&runtime.units, withdrawn) }.unwrap();
    let admission = admission::submit(&runtime.units, &runtime.room, unit).unwrap();
    let original = dispatch(runtime, unit);
    execution::withdraw_wait(&runtime.units, &runtime.room, &SET, unit, admission).unwrap();
    assert_eq!(service().settled, 0);
    vacate(runtime, original);
    assert_eq!(service().settled, 1);
    empty(runtime);
    let replacement = admission::submit(&runtime.units, &runtime.room, unit).unwrap();
    assert_ne!(replacement, admission);
    finish(runtime, unit, 7);

    let stopped =
        unsafe { limen_server::cross::founding::create(&runtime.units, available) }.unwrap();
    let admission = admission::submit(&runtime.units, &runtime.room, stopped).unwrap();
    let original = dispatch(runtime, stopped);
    unsafe { execution::stop_wait(&runtime.units, &runtime.room, &SET, stopped, admission) }
        .unwrap();
    assert_eq!(service().settled, 0);
    vacate(runtime, original);
    assert_eq!(service().settled, 1);
    empty(runtime);
    ending::finish_end(&runtime.units, &runtime.room, stopped).unwrap();
    assert_eq!(runtime.units.reap(stopped), Ok(End::Cancelled));

    let ending = unsafe { limen_server::cross::founding::create(&runtime.units, closed) }.unwrap();
    admission::submit(&runtime.units, &runtime.room, ending).unwrap();
    let original = dispatch(runtime, ending);
    QUEUE.delete(id, sender, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert_eq!(service().settled, 0);
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Pending));
    vacate(runtime, original);
    assert_eq!(service().settled, 1);
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Retired));
    let reused = QUEUE
        .create(Limits {
            message_bytes: 1,
            queued_bytes: 1,
        })
        .unwrap();
    assert_ne!(reused.id(), id);
    finish(runtime, ending, 1);
    empty(runtime);
    first_grant.release().unwrap();
    super::copy_material::reclaim(owner.publication(), first_grant.pend_id(), Slow);
    second_grant.release().unwrap();
    super::copy_material::reclaim(owner.publication(), second_grant.pend_id(), Slow);
    sender.release().unwrap();
    super::copy_material::reclaim(owner.publication(), sender.pend_id(), Slow);
    write("PASS copy-observation fifo=1 revocation=1 leave=1 close=1 reuse=1 withdraw=1 stop=1\n");
}
