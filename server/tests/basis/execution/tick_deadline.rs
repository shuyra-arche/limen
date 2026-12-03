//! One-source finite waits using the guest's original Sign and native reminder.

use core::{num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use limen_server::{
    basis::{
        room::Occupancy,
        sign::{Sign, Tick, TickOutcome},
        unit::End,
    },
    cross::execution::{self, Current, DeadlineError, DeadlineProgress},
    metal::{chrono::treaty::Clock, interrupt::treaty::Reminder},
};

pub(super) type LocalSign = Sign<'static, 2, Occupancy>;
static TICK: Tick<1, Occupancy> = Tick::new();

pub(super) fn listener(current: &mut Current, clock: &Clock, sign: &'static LocalSign) -> u64 {
    let original = current.occupancy().unwrap();
    let reached = clock.deadline(clock.sample().unwrap().count());
    // The fixture keeps the exact source, clock, comparator and dispatcher
    // service resident throughout each actual departure and re-submission.
    TICK.raise().unwrap();
    assert_eq!(
        unsafe { current.wait_tick_until(&TICK, sign, reached) },
        Ok(TickOutcome::Event)
    );
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(
        unsafe { current.wait_tick_until(&TICK, sign, reached) },
        Ok(TickOutcome::TimedOut)
    );
    assert_eq!(current.occupancy(), Ok(original));

    let far = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        unsafe { current.wait_tick_until(&TICK, sign, far) },
        Ok(TickOutcome::Event)
    );
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(
        unsafe { current.wait_tick_until(&TICK, sign, far) },
        Ok(TickOutcome::Cancelled)
    );
    assert_ne!(
        current.occupancy().unwrap().admission(),
        original.admission()
    );

    let start = clock.sample().unwrap();
    let delay = Duration::from_millis(300);
    assert_eq!(
        unsafe { current.wait_tick_until(&TICK, sign, start.after(delay).unwrap()) },
        Ok(TickOutcome::TimedOut)
    );
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= delay);
    73
}

pub(super) fn service<T: Reminder>(
    runtime: &Resident,
    sign: &'static LocalSign,
    timer: &mut T,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    // The native fixture retains the exclusive comparator and the exact route.
    unsafe {
        execution::service_tick_deadlines(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &TICK,
            sign,
            timer,
            NonZeroUsize::MIN,
        )
    }
}

pub(super) fn check<T>(
    runtime: &'static Resident,
    clock: &Clock,
    entry: fn(&mut Current) -> u64,
    timer: &mut T,
    mut service: impl FnMut(&mut T) -> DeadlineProgress,
    mut receive: impl FnMut(&mut T),
) {
    let units = &runtime.units;
    let room = &runtime.room;
    let dispatchers = &runtime.dispatchers;
    let enter = || execution::enter(units, room, dispatchers, runtime.terminal).unwrap();
    let vacate = |occupancy| execution::vacate(units, room, dispatchers, occupancy).unwrap();
    let unit = unsafe { execution::create(units, entry) }.unwrap();
    let admission = execution::submit(units, room, unit).unwrap();
    let event = enter().unwrap();
    assert_eq!(event.unit(), unit);
    assert_eq!(event.admission(), admission);
    vacate(event);
    TICK.raise().unwrap();

    let mut progress = |timer: &mut T| {
        let start = clock.sample().unwrap();
        loop {
            let result = service(timer);
            if result != DeadlineProgress::Recheck {
                return result;
            }
            assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(4));
        }
    };
    // These far deadlines never reach the comparator. Either surviving heap
    // registration would arm it even after the winning outcome was delivered.
    assert_eq!(progress(timer), DeadlineProgress::Idle);
    let cancelled = enter().unwrap();
    assert_eq!(cancelled.admission(), admission);
    execution::withdraw_tick(units, room, &TICK, unit, admission).unwrap();
    vacate(cancelled);
    assert_eq!(progress(timer), DeadlineProgress::Idle);
    assert_eq!(enter(), None);
    let replacement = execution::submit(units, room, unit).unwrap();
    let timeout = enter().unwrap();
    assert_eq!(timeout.admission(), replacement);
    assert_ne!(replacement, admission);
    vacate(timeout);
    assert_eq!(enter(), None);

    assert_eq!(progress(timer), DeadlineProgress::Armed);
    let start = clock.sample().unwrap();
    loop {
        receive(timer);
        match progress(timer) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => {}
            DeadlineProgress::Recheck => unreachable!(),
        }
        assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(4));
    }
    let returned = enter().unwrap();
    assert_eq!(returned.unit(), unit);
    assert_eq!(returned.admission(), replacement);
    assert_ne!(returned, timeout);
    vacate(returned);
    execution::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 73 }));
    assert_eq!(enter(), None);
}
