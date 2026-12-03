//! One-source finite waits using the guest's original Sign and native reminder.

use core::{num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use limen_server::{
    basis::{
        pend::DirectSlot,
        room::Occupancy,
        sign::{Sign, Tick, TickOutcome},
        unit::{End, Lifecycle, UnitPermit, UnitRights},
    },
    cross::execution::{self, Current, DeadlineError, DeadlineProgress},
    metal::{chrono::treaty::Clock, interrupt::treaty::Reminder, sync::treaty::TurnMode::Slow},
};

pub(super) mod copy;
mod grants;
pub(super) mod multiple;

pub(super) type LocalSign = Sign<'static, 2, Occupancy>;
static TICK: Tick<1, Occupancy> = Tick::new();
static OTHER: Tick<1, Occupancy> = Tick::new();

fn contender(current: &mut Current) -> u64 {
    let (clock, sign) = super::tick_sources();
    let later = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe { current.wait_tick_until(&OTHER, sign, later) },
        Err(execution::Error::Busy)
    );
    assert_eq!(current.occupancy(), Ok(original));
    72
}

fn listener(current: &mut Current) -> u64 {
    let (clock, sign) = super::tick_sources();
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
        unsafe { current.wait_tick_until(&OTHER, sign, start.after(delay).unwrap()) },
        Ok(TickOutcome::TimedOut)
    );
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= delay);
    73
}

pub(super) fn service<T: Reminder>(
    runtime: &Resident,
    tick: &Tick<1, Occupancy>,
    sign: &'static LocalSign,
    timer: &mut T,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    // The native fixture retains the exclusive comparator and the exact route.
    unsafe {
        execution::service_tick_deadlines(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            tick,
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
    mut service: impl FnMut(&mut T, &Tick<1, Occupancy>) -> DeadlineProgress,
    mut receive: impl FnMut(&mut T),
    service_copy: impl FnMut(&mut T, limen_server::basis::copy::QueueId) -> DeadlineProgress,
    service_multiple: impl FnMut(&mut T) -> DeadlineProgress,
) {
    let units = &runtime.units;
    let room = &runtime.room;
    let dispatchers = &runtime.dispatchers;
    let enter = || execution::enter(units, room, dispatchers, runtime.terminal).unwrap();
    let vacate = |occupancy| execution::vacate(units, room, dispatchers, occupancy).unwrap();
    let unit = unsafe { execution::create(units, listener) }.unwrap();
    let admission = execution::submit(units, room, unit).unwrap();
    let event = enter().unwrap();
    assert_eq!(event.unit(), unit);
    assert_eq!(event.admission(), admission);
    let plain_service =
        || execution::service_tick(units, room, dispatchers, &TICK, NonZeroUsize::MIN).unwrap();
    assert!(!plain_service().recheck);
    TICK.raise().unwrap();
    let pending = plain_service();
    assert_eq!(pending.settled, 0);
    assert!(pending.recheck);
    assert_eq!(service(timer, &TICK), DeadlineProgress::Recheck);
    vacate(event);

    // The deadline has been removed, but A still needs its original service
    // to deliver the result. A different Tick cannot take over the Sign yet.
    let competing = unsafe { execution::create(units, contender) }.unwrap();
    execution::submit(units, room, competing).unwrap();
    let rejected = enter().unwrap();
    assert_eq!(rejected.unit(), competing);
    vacate(rejected);
    execution::finish_end(units, room, competing).unwrap();
    assert_eq!(units.reap(competing), Ok(End::Returned { value: 72 }));

    let mut progress = |timer: &mut T, tick: &Tick<1, Occupancy>| {
        let start = clock.sample().unwrap();
        loop {
            let result = service(timer, tick);
            if result != DeadlineProgress::Recheck {
                return result;
            }
            assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(4));
        }
    };
    // These far deadlines never reach the comparator. Either surviving heap
    // registration would arm it even after the winning outcome was delivered.
    assert_eq!(progress(timer, &TICK), DeadlineProgress::Idle);
    let cancelled = enter().unwrap();
    assert_eq!(cancelled.admission(), admission);
    execution::withdraw_tick(units, room, &TICK, unit, admission).unwrap();
    vacate(cancelled);
    assert_eq!(progress(timer, &TICK), DeadlineProgress::Idle);
    assert_eq!(enter(), None);
    let replacement = execution::submit(units, room, unit).unwrap();
    let timeout = enter().unwrap();
    assert_eq!(timeout.admission(), replacement);
    assert_ne!(replacement, admission);
    vacate(timeout);

    // A plain deadline and a finite Tick now share this Sign's two prepaid
    // slots. The same comparator and bounded service must deliver both.
    let plain = unsafe { execution::create(units, pure.0) }.unwrap();
    let plain_admission = execution::submit(units, room, plain).unwrap();
    let plain_wait = enter().unwrap();
    assert_eq!(plain_wait.unit(), plain);
    assert_eq!(units.lifecycle(plain), Ok(Lifecycle::Live));
    vacate(plain_wait);
    assert_eq!(enter(), None);

    assert_eq!(progress(timer, &OTHER), DeadlineProgress::Armed);
    let start = clock.sample().unwrap();
    loop {
        receive(timer);
        match progress(timer, &OTHER) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => {}
            DeadlineProgress::Recheck => unreachable!(),
        }
        assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(4));
    }
    for _ in 0..2 {
        let returned = enter().unwrap();
        let (original, admission, value) = if returned.unit() == unit {
            (timeout, replacement, 73)
        } else {
            (plain_wait, plain_admission, pure.1)
        };
        assert_eq!(returned.unit(), original.unit());
        assert_eq!(returned.admission(), admission);
        assert_ne!(returned, original);
        vacate(returned);
        execution::finish_end(units, room, returned.unit()).unwrap();
        assert_eq!(units.reap(returned.unit()), Ok(End::Returned { value }));
    }
    assert_eq!(enter(), None);
    stop_pure(runtime);
    grants::check(runtime, timer, service, &mut receive);
    copy::check(runtime, clock, pure, timer, service_copy, &mut receive);
    multiple::check(runtime, clock, timer, service_multiple, receive);
}

static STOP: DirectSlot<UnitPermit> = DirectSlot::new();

fn parked(current: &mut Current) -> u64 {
    let (clock, sign) = super::tick_sources();
    let later = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    unsafe { current.wait_until(sign, later) }.unwrap();
    panic!("externally cancelled pure deadline resumed");
}

fn stop_pure(runtime: &'static Resident) {
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let (clock, sign) = super::tick_sources();
    let other = LocalSign::new(clock);
    for already_left in [false, true] {
        let unit = unsafe { execution::create_stoppable(units, parked) }.unwrap();
        let (grant, role) = units
            .issue_permit(unit, UnitRights::STOP, &STOP, Slow)
            .unwrap();
        execution::submit(units, room, unit).unwrap();
        let occupancy = execution::enter(units, room, dispatchers, runtime.terminal)
            .unwrap()
            .unwrap();
        if already_left {
            execution::vacate(units, room, dispatchers, occupancy).unwrap();
        }
        assert_eq!(
            execution::stop_deadline_with_permit(units, room, grant, &other, Slow),
            Err(execution::Error::Gone)
        );
        assert_eq!(
            execution::stop_with_permit(units, room, grant, Slow),
            Err(execution::Error::Busy)
        );
        assert_eq!(
            execution::stop_deadline_with_permit(units, room, grant, sign, Slow),
            Ok(execution::Stop::Selected)
        );
        if !already_left {
            assert_eq!(
                execution::finish_end(units, room, unit),
                Err(execution::Error::Busy)
            );
            execution::vacate(units, room, dispatchers, occupancy).unwrap();
        }
        execution::finish_end(units, room, unit).unwrap();
        assert_eq!(units.reap(unit), Ok(End::Cancelled));
        grant.release().unwrap();
        STOP.reclaim(role.branch_id(), Slow).unwrap();
    }
}
