//! Shared Sign arbitration with Tick and Copy's original source records.

use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::copy::Queue;
use limen_server::{
    basis::{
        copy::{CloseProgress, CopyWaits, Limits, Permit, QueueId, Rights},
        pend::{HoldingAccess, HoldingSlot, RootSupply},
        sign::{Tick, WaitOutcome, WaitResult},
        unit::End,
    },
    cross::{
        execution::Error,
        park::{self as execution, WaitSet, WaitSource},
    },
    metal::{
        platform::boot::treaty::write,
        sync::treaty::{TurnLock, TurnMode::Slow},
    },
};

use super::{dispatch, empty, finish, park, vacate};

static SET: WaitSet<1, 3> = WaitSet::new();
static QUIET: Tick<1> = Tick::new();
static OTHER: Tick<1> = Tick::new();
static SHUT: Tick<2> = Tick::new();
use limen_server::basis::{
    cage::{CageStorage, ObjectSlot},
    copy::QueueOwner,
};
static HOME: CageStorage = CageStorage::new();
static OBJECTS: [ObjectSlot<QueueOwner<1>>; 3] = [const { ObjectSlot::new() }; 3];
static QUEUE: Queue<1> = Queue::new();
static WAITS: CopyWaits<1> = CopyWaits::new();
static GRANTS: [HoldingSlot<Permit>; 4] = [const { HoldingSlot::new() }; 4];

#[derive(Clone, Copy)]
struct Input {
    queue: QueueId,
    pull: HoldingAccess<Permit>,
    send: HoldingAccess<Permit>,
}
static INPUT: TurnLock<Option<Input>> = TurnLock::new(None);

fn input() -> Input {
    INPUT.acquire(|input| input.unwrap()).unwrap()
}

fn copy(input: Input) -> WaitSource<'static> {
    WaitSource::Copy {
        queue: &QUEUE,
        id: input.queue,
        waits: &WAITS,
        permit: input.pull.into(),
    }
}

fn mixed_queue_capacities(current: &Current, ready: Input) {
    static PEER_HOME: CageStorage = CageStorage::new();
    static PEER_OBJECT: ObjectSlot<QueueOwner<2>> = ObjectSlot::new();
    static PEER: Queue<2> = Queue::new();
    static PEER_WAITS: CopyWaits<2> = CopyWaits::new();
    static PEER_GRANT: HoldingSlot<Permit> = HoldingSlot::new();

    let owner = PEER
        .create(Limits {
            message_bytes: 1,
            queued_bytes: 2,
        })
        .unwrap();
    let home = PEER_HOME.create().unwrap();
    let (owner, permit, _) = owner
        .publish_in(
            home.directory(),
            &PEER_OBJECT,
            Rights::PULL.union(Rights::DELETE),
            RootSupply::new(super::copy_material::supply(), &PEER_GRANT),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let id = owner.id();
    let quiet = WaitSource::Copy {
        queue: &PEER,
        id,
        waits: &PEER_WAITS,
        permit: permit.into(),
    };
    assert_eq!(
        unsafe { current.wait_any(&SET, &[quiet, copy(ready)]) },
        result(WaitOutcome::Event, Some(1))
    );
    PEER.delete(id, permit, Slow).unwrap();
    assert_eq!(PEER.advance_close(id, Slow), Ok(CloseProgress::Retired));
    permit.release().unwrap();
    super::copy_material::reclaim(owner.publication(), permit.pend_id(), Slow);
}

fn result(outcome: WaitOutcome, source: Option<u8>) -> Result<WaitResult, Error> {
    Ok(WaitResult { outcome, source })
}

fn immediate(current: &mut Current) -> u64 {
    let input = input();
    let original = current.occupancy().unwrap();
    mixed_queue_capacities(current, input);
    assert_eq!(
        unsafe {
            current.wait_any(
                &SET,
                &[
                    WaitSource::Tick(&QUIET),
                    copy(input),
                    WaitSource::Tick(&SHUT),
                ],
            )
        },
        result(WaitOutcome::SourceShut, Some(2))
    );
    assert_eq!(
        unsafe { current.wait_any(&SET, &[WaitSource::Tick(&QUIET), copy(input)]) },
        result(WaitOutcome::Event, Some(0))
    );
    assert_eq!(
        unsafe {
            current.wait_any(
                &SET,
                &[
                    WaitSource::Tick(&QUIET),
                    copy(Input {
                        pull: input.send,
                        ..input
                    }),
                ],
            )
        },
        Err(Error::Denied)
    );
    assert_eq!(
        unsafe { current.wait_any(&SET, &[WaitSource::Tick(&QUIET), WaitSource::Tick(&QUIET)]) },
        Err(Error::State)
    );
    assert_eq!(current.occupancy(), Ok(original));
    40
}

static BLOCKED: WaitSet<1, 1> = WaitSet::new();

fn blocked(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&BLOCKED, &[WaitSource::Tick(&OTHER)]) }
            .map(|result| result.outcome),
        Ok(WaitOutcome::Event)
    );
    41
}

fn rollback(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe { current.wait_any(&SET, &[WaitSource::Tick(&QUIET), WaitSource::Tick(&OTHER)]) },
        Err(Error::Capacity)
    );
    assert_eq!(current.occupancy(), Ok(original));
    42
}

fn event(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe { current.wait_any(&SET, &[WaitSource::Tick(&QUIET), copy(input())]) },
        result(WaitOutcome::Event, Some(0))
    );
    assert_ne!(current.occupancy().unwrap(), original);
    43
}

fn revoked(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&SET, &[copy(input()), WaitSource::Tick(&QUIET)]) },
        result(WaitOutcome::Cancelled, Some(0))
    );
    44
}

fn withdrawn(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe { current.wait_any(&SET, &[WaitSource::Tick(&QUIET), copy(input())]) },
        result(WaitOutcome::Cancelled, None)
    );
    assert_ne!(
        current.occupancy().unwrap().admission(),
        original.admission()
    );
    45
}

fn stopped(current: &mut Current) -> u64 {
    let _ = unsafe { current.wait_any(&SET, &[WaitSource::Tick(&QUIET), copy(input())]) };
    panic!("stopped wait resumed");
}

static WIDE: WaitSet<1, 32> = WaitSet::new();
static TICKS: [Tick<1>; 32] = [const { Tick::new() }; 32];

fn wide(current: &mut Current) -> u64 {
    let sources: [_; 32] = core::array::from_fn(|index| WaitSource::Tick(&TICKS[index]));
    assert_eq!(
        unsafe { current.wait_any(&WIDE, &sources) },
        result(WaitOutcome::Event, Some(31))
    );
    46
}

static CONCURRENT: WaitSet<2, 2> = WaitSet::new();

fn pair(current: &Current, start: usize, expected: u8) -> u64 {
    let sources = [
        WaitSource::Tick(&TICKS[start]),
        WaitSource::Tick(&TICKS[start + 1]),
    ];
    assert_eq!(
        unsafe { current.wait_any(&CONCURRENT, &sources) },
        result(WaitOutcome::Event, Some(expected))
    );
    start as u64
}

fn concurrent(runtime: &'static Resident) {
    let (units, room) = (&runtime.units, &runtime.room);
    let first =
        unsafe { limen_server::cross::founding::create(units, |current| pair(current, 0, 0)) }
            .unwrap();
    let second =
        unsafe { limen_server::cross::founding::create(units, |current| pair(current, 2, 1)) }
            .unwrap();
    park(runtime, first);
    park(runtime, second);
    TICKS[3].raise().unwrap();
    let pass = || {
        execution::service_waits(
            units,
            room,
            &runtime.dispatchers,
            &CONCURRENT,
            NonZeroUsize::new(4).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(pass().settled, 0);
    assert_eq!(pass().settled, 1);
    finish(runtime, second, 2);
    empty(runtime);

    TICKS[0].raise().unwrap();
    assert_eq!(pass().settled, 1);
    finish(runtime, first, 0);
    empty(runtime);
}

pub(super) fn check(runtime: &'static Resident) {
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let limits = Limits {
        message_bytes: 1,
        queued_bytes: 1,
    };
    let home = HOME.create().unwrap();
    let owner = QUEUE.create(limits).unwrap();
    let (owner, pull, _) = owner
        .publish_in(
            home.directory(),
            &OBJECTS[0],
            Rights::PULL,
            RootSupply::new(super::copy_material::supply(), &GRANTS[0]),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let (send, _) = owner
        .issue(
            pull,
            Rights::PUSH.union(Rights::DELETE),
            RootSupply::new(super::copy_material::supply(), &GRANTS[1]),
            Slow,
        )
        .unwrap();
    let queue = owner.id();
    INPUT
        .acquire(|input| *input = Some(Input { queue, pull, send }))
        .unwrap();

    SHUT.shut().unwrap();
    QUIET.raise().unwrap();
    let slot = QUEUE.reserve(queue, send, 1, Slow).unwrap();
    QUEUE.publish(slot, send, b"x", Slow).unwrap();
    let unit = unsafe { limen_server::cross::founding::create(units, immediate) }.unwrap();
    admission::submit(units, room, unit).unwrap();
    finish(runtime, unit, 40);
    QUIET.lower().unwrap();
    QUEUE.delete(queue, send, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(queue, Slow), Ok(CloseProgress::Pending));
    assert_eq!(QUEUE.advance_close(queue, Slow), Ok(CloseProgress::Retired));

    pull.release().unwrap();
    super::copy_material::reclaim(owner.publication(), pull.pend_id(), Slow);
    send.release().unwrap();
    super::copy_material::reclaim(owner.publication(), send.pend_id(), Slow);

    let held = unsafe { limen_server::cross::founding::create(units, blocked) }.unwrap();
    park(runtime, held);
    let unit = unsafe { limen_server::cross::founding::create(units, rollback) }.unwrap();
    admission::submit(units, room, unit).unwrap();
    finish(runtime, unit, 42);
    OTHER.raise().unwrap();
    assert_eq!(super::service(runtime, &BLOCKED), 1);
    finish(runtime, held, 41);

    let owner = QUEUE.create(limits).unwrap();
    let (owner, pull, revoke) = owner
        .publish_in(
            home.directory(),
            &OBJECTS[1],
            Rights::PULL,
            RootSupply::new(super::copy_material::supply(), &GRANTS[2]),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let (send, _) = owner
        .issue(
            pull,
            Rights::DELETE,
            RootSupply::new(super::copy_material::supply(), &GRANTS[3]),
            Slow,
        )
        .unwrap();
    let queue = owner.id();
    INPUT
        .acquire(|input| *input = Some(Input { queue, pull, send }))
        .unwrap();
    let progress =
        || execution::service_waits(units, room, dispatchers, &SET, NonZeroUsize::MIN).unwrap();

    let unit = unsafe { limen_server::cross::founding::create(units, withdrawn) }.unwrap();
    let admission = admission::submit(units, room, unit).unwrap();
    let departure = dispatch(runtime, unit);
    execution::withdraw_wait(units, room, &SET, unit, admission).unwrap();
    assert_eq!(progress().settled, 0);
    vacate(runtime, departure);
    assert_eq!(progress().settled, 1);
    empty(runtime);
    assert_ne!(admission::submit(units, room, unit).unwrap(), admission);
    finish(runtime, unit, 45);

    let unit = unsafe { limen_server::cross::founding::create(units, stopped) }.unwrap();
    let admission = admission::submit(units, room, unit).unwrap();
    let departure = dispatch(runtime, unit);
    unsafe { execution::stop_wait(units, room, &SET, unit, admission) }.unwrap();
    assert_eq!(progress().settled, 0);
    vacate(runtime, departure);
    assert_eq!(progress().settled, 1);
    empty(runtime);
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Cancelled));

    let unit = unsafe { limen_server::cross::founding::create(units, revoked) }.unwrap();
    park(runtime, unit);
    revoke.revoke().unwrap();
    QUIET.raise().unwrap();
    assert_eq!(progress().settled, 0);
    empty(runtime);
    assert_eq!(progress().settled, 1);
    finish(runtime, unit, 44);
    QUIET.lower().unwrap();
    QUEUE.delete(queue, send, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(queue, Slow), Ok(CloseProgress::Retired));

    pull.release().unwrap();
    super::copy_material::reclaim(owner.publication(), revoke.pend_id(), Slow);
    send.release().unwrap();
    super::copy_material::reclaim(owner.publication(), send.pend_id(), Slow);

    // A new queue generation and fresh branch reuse the same observation
    // supply. Select the first winner while the original Unit is leaving.
    let owner = QUEUE.create(limits).unwrap();
    let (owner, pull, _) = owner
        .publish_in(
            home.directory(),
            &OBJECTS[2],
            Rights::PULL,
            RootSupply::new(super::copy_material::supply(), &GRANTS[2]),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let (send, _) = owner
        .issue(
            pull,
            Rights::DELETE,
            RootSupply::new(super::copy_material::supply(), &EVENT_SEND),
            Slow,
        )
        .unwrap();
    let queue = owner.id();
    INPUT
        .acquire(|input| *input = Some(Input { queue, pull, send }))
        .unwrap();
    let unit = unsafe { limen_server::cross::founding::create(units, event) }.unwrap();
    admission::submit(units, room, unit).unwrap();
    let departure = dispatch(runtime, unit);
    QUIET.raise().unwrap();
    let selected = progress();
    assert_eq!(selected.settled, 0);
    assert!(selected.recheck);
    QUEUE.delete(queue, send, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(queue, Slow), Ok(CloseProgress::Pending));
    assert_eq!(progress().settled, 0);
    assert_eq!(QUEUE.advance_close(queue, Slow), Ok(CloseProgress::Retired));
    vacate(runtime, departure);
    assert_eq!(progress().settled, 1);
    finish(runtime, unit, 43);

    pull.release().unwrap();
    super::copy_material::reclaim(owner.publication(), pull.pend_id(), Slow);
    send.release().unwrap();
    super::copy_material::reclaim(owner.publication(), send.pend_id(), Slow);

    let unit = unsafe { limen_server::cross::founding::create(units, wide) }.unwrap();
    park(runtime, unit);
    TICKS[31].raise().unwrap();
    let wide = || {
        execution::service_waits(
            units,
            room,
            dispatchers,
            &WIDE,
            NonZeroUsize::new(32).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(wide().settled, 0);
    empty(runtime);
    assert_eq!(wide().settled, 1);
    finish(runtime, unit, 46);
    concurrent(runtime);
    write(
        "PASS sign-multiple immediate=1 rollback=1 revocation=1 leave=1 withdraw=1 stop=1 sources=32 concurrent=2\n",
    );
}

static EVENT_SEND: HoldingSlot<Permit> = HoldingSlot::new();
