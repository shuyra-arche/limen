//! One-source finite waits using the guest's original Sign and native reminder.

use core::{num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::occupancy::stop as execution_stop;
use limen_server::cross::occupancy::stop::Error as StopError;
use limen_server::cross::park::retirement as park_retirement;
use {
    limen_server::{
        basis::{
            pend::{HoldingSlot, RootSupply},
            room::Occupancy,
            sign::{Sign, Tick, WaitOutcome},
            unit::{End, Lifecycle, UnitPermit, UnitRights},
        },
        cross::park::{
            self as execution, DeadlineError, DeadlineProgress, Schedule, WaitSet, WaitSource,
        },
        utils::sync::treaty::TurnMode::Slow,
    },
    metal::{
        chrono::treaty::{Clock, Deadline},
        interrupt::treaty::Reminder,
    },
};

pub(super) mod copy;
mod grants;
pub(super) mod multiple;
pub(super) mod wide;

pub(super) const SERVICE_LIMIT: Duration = Duration::from_secs(4);

pub(super) type LocalSign = Sign<'static, 2, Occupancy>;
type SingleWait = WaitSet<1, 1>;
static SET: SingleWait = WaitSet::new();
static OTHER_SET: SingleWait = WaitSet::new();
static TICK: Tick<1> = Tick::new();
static OTHER: Tick<1> = Tick::new();

fn contender(current: &mut Current) -> u64 {
    let (clock, sign) = super::tick_sources();
    let later = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    let original = current.occupancy().unwrap();
    assert_eq!(
        unsafe { current.wait_any_until(&OTHER_SET, &[WaitSource::Tick(&OTHER)], sign, later) }
            .map(|result| result.outcome),
        Err(limen_server::cross::park::Error::Busy)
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
    let wait = |set, tick, deadline| {
        unsafe { current.wait_any_until(set, &[WaitSource::Tick(tick)], sign, deadline) }
            .map(|result| result.outcome)
    };
    TICK.raise().unwrap();
    assert_eq!(wait(&SET, &TICK, reached), Ok(WaitOutcome::Event));
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(wait(&SET, &TICK, reached), Ok(WaitOutcome::TimedOut));
    assert_eq!(current.occupancy(), Ok(original));

    let far = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    assert_eq!(wait(&SET, &TICK, far), Ok(WaitOutcome::Event));
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(wait(&SET, &TICK, far), Ok(WaitOutcome::Cancelled));
    assert_ne!(
        current.occupancy().unwrap().admission(),
        original.admission()
    );

    let start = clock.sample().unwrap();
    let delay = Duration::from_millis(300);
    assert_eq!(
        wait(&OTHER_SET, &OTHER, start.after(delay).unwrap()),
        Ok(WaitOutcome::TimedOut)
    );
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= delay);
    73
}

pub(super) fn service<T: Reminder>(
    runtime: &Resident,
    set: &SingleWait,
    sign: &'static LocalSign,
    timer: &mut T,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    // The native fixture retains the exclusive comparator and the exact route.
    unsafe {
        execution::service_wait_deadlines(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            set,
            sign,
            timer,
            NonZeroUsize::MIN,
        )
    }
}

pub(super) fn schedule<T: Reminder>(
    runtime: &Resident,
    set: &SingleWait,
    timer: &mut T,
    deadline: Deadline<'_>,
) -> Result<Schedule<'static>, DeadlineError<T::Failure>> {
    let (_, sign) = super::tick_sources();
    // The fixture owns the comparator and its matching native receiver.
    unsafe {
        execution::schedule(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            set,
            sign,
            timer,
            deadline,
            NonZeroUsize::MIN,
        )
    }
}

pub(super) fn check<T>(
    runtime: &'static Resident,
    clock: &Clock,
    pure: (fn(&mut Current) -> u64, u64),
    timer: &mut T,
    mut service: impl FnMut(&mut T, &SingleWait) -> DeadlineProgress,
    mut receive: impl FnMut(&mut T),
    mut schedule: impl FnMut(&mut T, &SingleWait, Deadline<'_>) -> Schedule<'static>,
    service_copy: impl FnMut(&mut T) -> DeadlineProgress,
    service_multiple: impl FnMut(&mut T) -> DeadlineProgress,
    service_wide: impl FnMut(&mut T) -> DeadlineProgress,
) {
    let units = &runtime.units;
    let room = &runtime.room;
    let dispatchers = &runtime.dispatchers;
    let enter = || occupancy_entry::enter(units, room, dispatchers, runtime.terminal).unwrap();
    let vacate = |occupancy| occupancy_leave::vacate(units, room, dispatchers, occupancy).unwrap();
    let unit = unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
    let admission = admission::submit(units, room, unit).unwrap();
    let event = enter().unwrap();
    assert_eq!(event.unit(), unit);
    assert_eq!(event.admission(), admission);
    let plain_service =
        || execution::service_waits(units, room, dispatchers, &SET, NonZeroUsize::MIN).unwrap();
    // The original clock owns the finite wait, even while its source is quiet.
    assert_eq!(
        plain_service(),
        execution::WaitProgress {
            settled: 0,
            recheck: true
        }
    );
    TICK.raise().unwrap();
    let pending = plain_service();
    assert_eq!(pending.settled, 0);
    assert!(pending.recheck);
    assert_eq!(service(timer, &SET), DeadlineProgress::Recheck);
    vacate(event);

    // The deadline has been removed, but A still needs its original service
    // to deliver the result. A different Tick cannot take over the Sign yet.
    let competing = unsafe { limen_server::cross::founding::create(units, contender) }.unwrap();
    admission::submit(units, room, competing).unwrap();
    let rejected = enter().unwrap();
    assert_eq!(rejected.unit(), competing);
    vacate(rejected);
    ending::finish_end(units, room, competing).unwrap();
    assert_eq!(units.reap(competing), Ok(End::Returned { value: 72 }));

    let mut progress = |timer: &mut T, set: &SingleWait| {
        let start = clock.sample().unwrap();
        loop {
            let result = service(timer, set);
            if result != DeadlineProgress::Recheck {
                return result;
            }
            assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < SERVICE_LIMIT);
        }
    };
    // These far deadlines never reach the comparator. Either surviving heap
    // registration would arm it even after the winning outcome was delivered.
    assert_eq!(progress(timer, &SET), DeadlineProgress::Idle);
    let cancelled = enter().unwrap();
    assert_eq!(cancelled.admission(), admission);
    execution::withdraw_wait(units, room, &SET, unit, admission).unwrap();
    vacate(cancelled);
    assert_eq!(progress(timer, &SET), DeadlineProgress::Idle);
    assert_eq!(enter(), None);
    let replacement = admission::submit(units, room, unit).unwrap();
    let timeout = enter().unwrap();
    assert_eq!(timeout.admission(), replacement);
    assert_ne!(replacement, admission);
    vacate(timeout);

    // A plain deadline and a finite Tick now share this Sign's two prepaid
    // slots. The same comparator and bounded service must deliver both.
    let plain = unsafe { limen_server::cross::founding::create(units, pure.0) }.unwrap();
    let plain_admission = admission::submit(units, room, plain).unwrap();
    // An expired dispatch appointment wins over the future Tock. With a
    // later appointment instead, that same Tock must wake the actual
    // comparator before the service is called again.
    let start = clock.sample().unwrap();
    assert!(matches!(
        schedule(timer, &OTHER_SET, clock.deadline(0)),
        Schedule::Recheck
    ));
    let later = start.after(Duration::from_secs(30)).unwrap();
    assert!(matches!(
        schedule(timer, &OTHER_SET, later),
        Schedule::Dispatch { next_wait: Some(_) }
    ));
    receive(timer);
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < SERVICE_LIMIT);
    let plain_wait = enter().unwrap();
    assert_eq!(plain_wait.unit(), plain);
    assert_eq!(units.lifecycle(plain), Ok(Lifecycle::Living));
    vacate(plain_wait);
    assert_eq!(enter(), None);

    assert_eq!(progress(timer, &OTHER_SET), DeadlineProgress::Armed);
    let start = clock.sample().unwrap();
    loop {
        receive(timer);
        match progress(timer, &OTHER_SET) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => {}
            DeadlineProgress::Recheck => unreachable!(),
        }
        assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < SERVICE_LIMIT);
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
        ending::finish_end(units, room, returned.unit()).unwrap();
        assert_eq!(units.reap(returned.unit()), Ok(End::Returned { value }));
    }
    assert_eq!(enter(), None);
    // An idle Room has no slice to expire. Re-observe its publication
    // revision at the native sleep boundary.
    match schedule(timer, &OTHER_SET, clock.deadline(0)) {
        Schedule::Idle(idle) => assert!(!idle.changed()),
        _ => panic!("idle should ignore the supplied dispatch deadline"),
    }
    stop_pure(runtime);
    grants::check(runtime, timer, service, &mut receive);
    copy::check(runtime, clock, pure, timer, service_copy, &mut receive);
    multiple::check(runtime, clock, timer, service_multiple, receive);
    wide::check(runtime, timer, service_wide);
}

static STOP: HoldingSlot<UnitPermit> = HoldingSlot::new();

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
    let records = super::wait_material::unit::supply();
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let (clock, sign) = super::tick_sources();
    let other = LocalSign::new(clock);
    for already_left in [false, true] {
        let unit =
            unsafe { limen_server::cross::founding::create_stoppable(units, parked) }.unwrap();
        static UNIT_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
        let (_home, unit_object) = UNIT_HOME[usize::from(already_left)].publish(units, unit);
        let (grant, role) = unit_object
            .issue_permit(
                units,
                UnitRights::STOP,
                RootSupply::new(records, &STOP),
                Slow,
            )
            .unwrap();
        admission::submit(units, room, unit).unwrap();
        let occupancy = occupancy_entry::enter(units, room, dispatchers, runtime.terminal)
            .unwrap()
            .unwrap();
        if already_left {
            occupancy_leave::vacate(units, room, dispatchers, occupancy).unwrap();
        }
        assert_eq!(
            park_retirement::stop_deadline_with_permit(units, room, grant, &other, Slow),
            Err(limen_server::cross::park::Error::Gone)
        );
        assert_eq!(
            execution_stop::stop_with_permit(units, room, grant, Slow),
            Err(StopError::Busy)
        );
        assert_eq!(
            park_retirement::stop_deadline_with_permit(units, room, grant, sign, Slow),
            Ok(limen_server::cross::occupancy::stop::Stop::Selected)
        );
        if !already_left {
            assert_eq!(
                ending::finish_end(units, room, unit),
                Err(EndingError::Busy)
            );
            occupancy_leave::vacate(units, room, dispatchers, occupancy).unwrap();
        }
        ending::finish_end(units, room, unit).unwrap();
        assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
        grant.release().unwrap();
        super::wait_material::unit_roots::discover(&unit_object, records, role.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
}
