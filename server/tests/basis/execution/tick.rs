//! A trusted Tick wait across actual Unit departures and Room admissions.

use super::{dispatch, execution, finish};
use core::num::NonZeroUsize;
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        room::{self, AdmissionId, Occupancy},
        sign::{Tick, TickError, WaitOutcome},
        unit::{End, Lifecycle},
    },
    cross::{
        execution::Error,
        park::{self as handoff, WaitSet, WaitSource},
    },
};

static SET: WaitSet<1, 1> = WaitSet::new();
static TICK: Tick<1> = Tick::new();
static OTHER: WaitSet<1, 1> = WaitSet::new();

fn wait(current: &mut Current) -> Result<WaitOutcome, Error> {
    // The resident dispatcher services this Tick until every wait settles.
    unsafe { current.wait_any(&SET, &[WaitSource::Tick(&TICK)]) }.map(|result| result.outcome)
}

fn listener(current: &mut Current) -> u64 {
    let first = current.occupancy().unwrap();
    assert_eq!(wait(current), Ok(WaitOutcome::Event));
    assert_eq!(current.occupancy(), Ok(first));
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(TICK.lower(), Ok(false));

    // This wait resolves after Vacate and runs on a fresh occupancy.
    assert_eq!(wait(current), Ok(WaitOutcome::Event));
    let resumed = current.occupancy().unwrap();
    assert_ne!(resumed, first);
    assert_eq!(resumed.admission(), first.admission());
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(TICK.lower(), Ok(false));

    // Event won before both Withdraw and Vacate. Lower already consumed it.
    assert_eq!(wait(current), Ok(WaitOutcome::Event));
    assert_eq!(TICK.lower(), Ok(false));
    let readmitted = current.occupancy().unwrap().admission();
    assert_ne!(readmitted, first.admission());

    // This admission was withdrawn. Only a new submission resumes the Unit.
    assert_eq!(wait(current), Ok(WaitOutcome::Cancelled));
    assert_ne!(current.occupancy().unwrap().admission(), readmitted);

    assert_eq!(wait(current), Ok(WaitOutcome::SourceShut));
    let last = current.occupancy().unwrap();
    assert_eq!(wait(current), Ok(WaitOutcome::SourceShut));
    assert_eq!(current.occupancy(), Ok(last));
    1
}

fn excess_waiter(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    assert_eq!(wait(current), Err(Error::Capacity));
    assert_eq!(current.occupancy(), Ok(original));
    2
}

fn service() -> usize {
    let runtime = execution();
    handoff::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        &SET,
        NonZeroUsize::MIN,
    )
    .unwrap()
    .settled
}

fn vacate(occupancy: Occupancy) {
    let runtime = execution();
    assert_eq!(runtime.dispatchers.pending_leave(), Ok(Some(occupancy)));
    occupancy_leave::vacate(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        occupancy,
    )
    .unwrap();
}

fn enter() -> Result<Option<Occupancy>, limen_server::cross::occupancy::Error> {
    let runtime = execution();
    occupancy_entry::enter(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        runtime.terminal,
    )
}

fn withdraw(set: &WaitSet<1, 1>, original: Occupancy, admission: AdmissionId) -> Result<(), Error> {
    let runtime = execution();
    handoff::withdraw_wait(
        &runtime.units,
        &runtime.room,
        set,
        original.unit(),
        admission,
    )
}

fn abandonable_listener(current: &mut Current) -> u64 {
    wait(current).unwrap();
    panic!("a terminally stopped Tick wait resumed");
}

fn check_terminal_stop(event_first: bool) {
    let runtime = execution();
    let units = &runtime.units;
    let room = &runtime.room;
    // The suspended call has no cleanup or resources owned by its stack.
    let unit =
        unsafe { limen_server::cross::founding::create(units, abandonable_listener) }.unwrap();
    let admission = admission::submit(units, room, unit).unwrap();
    let original = dispatch(unit);
    assert_eq!(
        unsafe { handoff::stop_wait(units, room, &OTHER, unit, admission) },
        Err(Error::Gone)
    );
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    if event_first {
        TICK.raise().unwrap();
        assert_eq!(service(), 0);
        assert_eq!(TICK.lower(), Ok(true));
    } else {
        // The real leave was accepted while the original Tock was still Armed.
        vacate(original);
    }

    unsafe { handoff::stop_wait(units, room, &SET, unit, admission) }.unwrap();
    unsafe { handoff::stop_wait(units, room, &SET, unit, admission) }.unwrap();
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Ending));
    assert_eq!(
        admission::submit(units, room, unit),
        Err(AdmissionError::UnitNotLive)
    );
    assert_eq!(
        ending::finish_end(units, room, unit),
        Err(EndingError::Busy)
    );
    if event_first {
        // The original Event won, but the still Occupied Room cannot settle.
        assert_eq!(service(), 0);
        assert_eq!(enter(), Err(OccupancyError::Busy));
        vacate(original);
    }
    assert_eq!(enter(), Ok(None));
    assert_eq!(
        ending::finish_end(units, room, unit),
        Err(EndingError::Busy)
    );
    assert_eq!(service(), 1);
    assert_eq!(service(), 0);
    assert_eq!(enter(), Ok(None));
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Cancelled));
}

pub(super) fn check() {
    check_terminal_stop(true);
    check_terminal_stop(false);
    let runtime = execution();
    let units = &runtime.units;
    let room = &runtime.room;
    let unit = unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
    let initial = admission::submit(units, room, unit).unwrap();
    room.withdraw_unstarted(unit, initial).unwrap();
    let admitted = admission::submit(units, room, unit).unwrap();
    assert_ne!(admitted, initial);
    assert_eq!(
        room.withdraw_unstarted(unit, initial),
        Err(room::Error::Gone)
    );
    TICK.raise().unwrap();
    TICK.raise().unwrap();
    let parked = dispatch(unit);
    assert_eq!(parked.admission(), admitted);

    TICK.raise().unwrap();
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(service(), 0);
    vacate(parked);
    assert_eq!(service(), 0);
    assert_eq!(enter(), Ok(None));

    let excess = unsafe { limen_server::cross::founding::create(units, excess_waiter) }.unwrap();
    admission::submit(units, room, excess).unwrap();
    finish(excess, dispatch(excess), 2);
    assert_eq!(units.reap(excess), Ok(End::Returned { value: 2 }));

    TICK.raise().unwrap();
    assert_eq!(service(), 1);
    assert_eq!(
        room.withdraw_unstarted(unit, admitted),
        Err(room::Error::Busy)
    );
    let leaving = dispatch(unit);
    assert_ne!(leaving, parked);
    TICK.raise().unwrap();
    assert_eq!(service(), 0);
    withdraw(&SET, leaving, admitted).unwrap();
    assert_eq!(TICK.lower(), Ok(true));
    assert_eq!(enter(), Err(OccupancyError::Busy));
    vacate(leaving);
    assert_eq!(service(), 1);
    assert_eq!(enter(), Ok(None));
    assert_eq!(
        ending::stop_dormant(units, room, unit),
        Err(EndingError::Busy)
    );

    let readmitted = admission::submit(units, room, unit).unwrap();
    assert_ne!(readmitted, admitted);
    let cancelled = dispatch(unit);
    assert_eq!(cancelled.admission(), readmitted);
    assert_eq!(withdraw(&OTHER, cancelled, readmitted), Err(Error::Gone));
    assert_eq!(withdraw(&SET, cancelled, admitted), Err(Error::Gone));
    withdraw(&SET, cancelled, readmitted).unwrap();
    withdraw(&SET, cancelled, readmitted).unwrap();
    assert_eq!(
        admission::submit(units, room, unit),
        Err(AdmissionError::Busy)
    );
    vacate(cancelled);
    assert_eq!(service(), 1);
    assert_eq!(enter(), Ok(None));
    assert_eq!(
        ending::stop_dormant(units, room, unit),
        Err(EndingError::Busy)
    );

    let replacement = admission::submit(units, room, unit).unwrap();
    assert_ne!(replacement, readmitted);
    let last = dispatch(unit);
    assert_eq!(last.admission(), replacement);
    assert_eq!(withdraw(&SET, last, readmitted), Err(Error::Gone));
    vacate(last);
    TICK.shut().unwrap();
    assert_eq!(TICK.raise(), Err(TickError::Shutting));
    assert_eq!(TICK.lower(), Err(TickError::Shutting));
    assert_eq!(service(), 1);
    finish(unit, dispatch(unit), 1);
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 1 }));
    assert_eq!(service(), 0);
    assert_eq!(enter(), Ok(None));
}
