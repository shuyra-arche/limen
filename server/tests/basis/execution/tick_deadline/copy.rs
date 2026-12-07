//! Copy and ordinary deadlines share the local native reminder.

use core::{fmt::Write, num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use limen_server::cross::copy::Queue;
use limen_server::{
    basis::{
        copy::{CloseProgress, CopyWaits, Limits, Permit, QueueId, Rights},
        pend::{HoldingAccess, HoldingSlot, RootSupply},
        sign::WaitOutcome,
        unit::End,
    },
    cross::execution::{self, Current, DeadlineError, DeadlineProgress, WaitSet, WaitSource},
    metal::{
        chrono::treaty::Clock,
        interrupt::treaty::Reminder,
        platform::boot::treaty::write,
        sync::treaty::{TurnLock, TurnMode::Slow},
    },
};

use super::LocalSign;

static SET: WaitSet<1, 1> = WaitSet::new();
use limen_server::basis::{cage::ObjectSlot, copy::QueueOwner};
static HOME: limen_server::basis::cage::CageStorage = limen_server::basis::cage::CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<1>> = ObjectSlot::new();
static QUEUE: Queue<1> = Queue::new();
static WAITS: CopyWaits<1> = CopyWaits::new();
static ROOT: HoldingSlot<Permit> = HoldingSlot::new();
static INPUT: TurnLock<Option<(QueueId, HoldingAccess<Permit>)>> = TurnLock::new(None);

const DELAY: Duration = Duration::from_millis(300);

fn observe(current: &mut Current, delay: Duration) -> WaitOutcome {
    let (id, grant) = INPUT.acquire(|input| input.unwrap()).unwrap();
    let (clock, sign) = super::super::tick_sources();
    let deadline = clock.sample().unwrap().after(delay).unwrap();
    let source = WaitSource::Copy {
        queue: &QUEUE,
        id,
        waits: &WAITS,
        permit: grant.into(),
    };
    unsafe { current.wait_any_until(&SET, &[source], sign, deadline) }
        .unwrap()
        .outcome
}

fn available(current: &mut Current) -> u64 {
    assert_eq!(
        observe(current, Duration::from_secs(60)),
        WaitOutcome::Event
    );
    29
}

fn due(current: &mut Current) -> u64 {
    let (clock, _) = super::super::tick_sources();
    let start = clock.sample().unwrap();
    assert_eq!(observe(current, DELAY), WaitOutcome::TimedOut);
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= DELAY);
    31
}

pub(in super::super) fn service<T: Reminder>(
    runtime: &Resident,
    sign: &'static LocalSign,
    timer: &mut T,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    // The native fixture retains the exclusive comparator and its receiver.
    unsafe {
        execution::service_wait_deadlines(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &SET,
            sign,
            timer,
            NonZeroUsize::MIN,
        )
    }
}

pub(super) fn check<T>(
    runtime: &'static Resident,
    clock: &Clock,
    pure: (fn(&mut Current) -> u64, u64),
    timer: &mut T,
    mut service: impl FnMut(&mut T) -> DeadlineProgress,
    mut receive: impl FnMut(&mut T),
) {
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let enter = || execution::enter(units, room, dispatchers, runtime.terminal).unwrap();
    let vacate = |occupancy| execution::vacate(units, room, dispatchers, occupancy).unwrap();
    let owner = QUEUE
        .create(Limits {
            message_bytes: 1,
            queued_bytes: 1,
        })
        .unwrap();
    let home = HOME.create().unwrap();
    let rights = Rights::PULL.union(Rights::PUSH).union(Rights::DELETE);
    let (owner, grant, _) = owner
        .publish_in(
            home.directory(),
            &OBJECT,
            rights,
            RootSupply::new(super::super::copy_material::supply(), &ROOT),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let id = owner.id();
    INPUT.acquire(|input| *input = Some((id, grant))).unwrap();

    let unit = unsafe { execution::create(units, due) }.unwrap();
    let plain = unsafe { execution::create(units, pure.0) }.unwrap();
    let mut parked = [None; 2];
    for (index, unit) in [unit, plain].into_iter().enumerate() {
        execution::submit(units, room, unit).unwrap();
        let original = enter().unwrap();
        assert_eq!(original.unit(), unit);
        vacate(original);
        parked[index] = Some(original);
        if let Some(mut out) = limen_server::metal::platform::boot::treaty::console() {
            writeln!(out, "TRACE D: mixed parked {index} {original:?}").unwrap();
        }
    }
    assert_eq!(enter(), None);
    write("TRACE D: mixed Copy/pure first service\n");
    assert_eq!(service(timer), DeadlineProgress::Armed);
    let start = clock.sample().unwrap();
    let mut progress = DeadlineProgress::Armed;
    loop {
        while let Some(returned) = enter() {
            let index = usize::from(returned.unit() == plain);
            let original = parked[index].take().unwrap();
            if let Some(mut out) = limen_server::metal::platform::boot::treaty::console() {
                writeln!(out, "TRACE D: mixed returning {index} {returned:?}").unwrap();
            }
            assert_eq!(returned.unit(), original.unit());
            assert_eq!(returned.admission(), original.admission());
            assert_ne!(returned, original);
            vacate(returned);
            execution::finish_end(units, room, returned.unit()).unwrap();
            let value = if index == 0 { 31 } else { pure.1 };
            assert_eq!(units.reap(returned.unit()), Ok(End::Returned { value }));
        }
        match progress {
            DeadlineProgress::Idle => break,
            DeadlineProgress::Recheck => {}
            DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => receive(timer),
        }
        assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(4));
        progress = service(timer);
    }
    assert!(parked.iter().all(Option::is_none));

    write("TRACE D: mixed timeouts completed\n");
    let slot = QUEUE.reserve(id, grant, 1, Slow).unwrap();
    let unit = unsafe { execution::create(units, available) }.unwrap();
    execution::submit(units, room, unit).unwrap();
    let original = enter().unwrap();
    assert_eq!(original.unit(), unit);
    QUEUE.publish(slot, grant, b"a", Slow).unwrap();
    write("TRACE D: Copy event before Vacate\n");
    assert_eq!(service(timer), DeadlineProgress::Recheck);
    vacate(original);
    assert_eq!(service(timer), DeadlineProgress::Idle);
    let returned = enter().unwrap();
    assert_eq!(returned.unit(), unit);
    assert_ne!(returned, original);
    vacate(returned);
    execution::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 29 }));

    QUEUE.delete(id, grant, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Retired));
    assert_eq!(enter(), None);
    grant.release().unwrap();
    super::super::copy_material::reclaim(owner.publication(), grant.pend_id(), Slow);
    write("PASS copy-deadline native-irq=1 shared=1 event-before-leave=1\n");
}
