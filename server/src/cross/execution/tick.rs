//! Direct observation of a trusted kernel Tick from a cooperative Unit.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        room::{self, AdmissionId, LeaveDestination, Occupancy, Room},
        sign::{Sign, Tick, TickArm, TickDeadline, TickError, TickOutcome, TickWaitId},
        unit::{End, Lifecycle, Queue, UnitId},
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{DispatchSet, ProcessorId},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

use super::{Current, Error, UnitPool, check_dispatchers};

impl From<TickError> for Error {
    fn from(error: TickError) -> Self {
        match error {
            TickError::Acquire(error) => error.into(),
            TickError::Shutting | TickError::Gone => Self::Gone,
            TickError::Capacity => Self::Capacity,
            TickError::State => Self::State,
        }
    }
}

fn with_tick<const N: usize, R>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    with_tick_index::<N, 0, _>(units, room, tick, None, operation)
}

pub(super) fn with_tick_index<const N: usize, const D: usize, R>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    room.check_scope(units.scope)?;
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&tick.state).expect("Tick and its observations");
    if let Some(sign) = sign {
        plan.insert(&sign.deadlines).expect("deadline index");
    }
    plan.acquire(TurnMode::Slow, operation)?
}

pub(super) fn wait<const N: usize, const D: usize>(
    current: &Current,
    tick: &'static Tick<N, Occupancy>,
    limit: Option<(&'static Sign<'static, D, Occupancy>, Deadline<'_>)>,
) -> Result<TickOutcome, Error> {
    if current.funded.is_some() {
        return Err(Error::Unsupported);
    }
    let running = current.running()?;
    let original = running.occupancy;
    let unit = current.unit;
    let finite = limit
        .map(|(sign, deadline)| {
            let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
            if count == u64::MAX || original.processor() != sign.clock.processor() {
                return Err(Error::Timing);
            }
            Ok((sign, count))
        })
        .transpose()?;
    let (arm, continuation) = with_tick_index(
        current.units,
        current.room,
        tick,
        finite.map(|(sign, _)| sign),
        |held| {
            let units = held.access(&current.units.state).expect("Unit");
            units.check_tick_result_slot(unit)?;
            let (binding, continuation) = units.live(unit)?;
            if binding.queue != Queue::Ordinary {
                return Err(Error::Unsupported);
            }
            if finite.is_some() && binding.affinity != Some(ProcessorId::new(original.processor()))
            {
                return Err(Error::Unsupported);
            }
            held.access(&current.room.state)
                .expect("Room")
                .check_tick_arm(original)?;
            if let Some((sign, count)) = finite {
                let (observations, deadlines) = held
                    .access_pair(&tick.state, &sign.deadlines)
                    .expect("Tick and clock");
                if let Some(outcome) = observations.immediate() {
                    return Ok((TickArm::Immediate(outcome), continuation));
                }
                if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
                    return Ok((TickArm::Immediate(TickOutcome::TimedOut), continuation));
                }
                if observations
                    .clock()
                    .is_some_and(|clock| clock != sign.identity())
                    || !deadlines.accepts_tick(observations.identity())
                {
                    return Err(Error::Busy);
                }
                if !deadlines.has_capacity() {
                    return Err(Error::Capacity);
                }
            }
            let (room, observations) = held
                .access_pair(&current.room.state, &tick.state)
                .expect("Room and Tick");
            let arm = observations.arm(original)?;
            if let TickArm::Armed(wait) = arm
                && let Err(error) = room.request_leave(original, LeaveDestination::Tick(wait))
            {
                observations
                    .unarm(wait, original)
                    .expect("unpublished Tick wait");
                return Err(error.into());
            }
            if let (TickArm::Armed(wait), Some((sign, count))) = (arm, finite) {
                let (observations, deadlines) = held
                    .access_pair(&tick.state, &sign.deadlines)
                    .expect("Tick and clock");
                let registration = deadlines
                    .arm_tick(original, count, wait)
                    .expect("prepaid original deadline");
                observations
                    .bind_deadline(
                        wait,
                        original,
                        TickDeadline {
                            sign: sign.identity(),
                            registration,
                            count,
                        },
                    )
                    .expect("new Tick wait");
            }
            Ok((arm, continuation))
        },
    )?;

    match arm {
        TickArm::Immediate(outcome) => Ok(outcome),
        TickArm::Armed(wait) => {
            // Arm published the precise leave target. Only Settle, after the
            // actual departure, can put the outcome in this Unit's continuation.
            unsafe { running.local.leave(original, continuation) };
            // Every dispatch starts with idle synchronization on an attached
            // Executor whose resident supply covers at least three nodes. A
            // single Turn queues even under contention. Its exact result was
            // installed before this continuation became dispatchable.
            Ok(current
                .units
                .state
                .acquire(|units| units.take_tick_result(unit, wait))
                .expect("ordinary resumed Executor with its resident Turn supply")
                .expect("settled result of this continuation"))
        }
    }
}

/// Outcome of one bounded pass over this Tick's registrations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickProgress {
    /// Waits settled during this call, including those discarded for an Ending Unit.
    pub settled: usize,
    /// More delivery work was visible when the Tick's Turn was released.
    pub recheck: bool,
}

/// Visit up to `budget` Tick slots from the Tick's retained cursor. A resolved
/// wait remains discoverable until Room has consumed its real machine leave.
/// Retry `recheck` after progressing outstanding departures. While a finite
/// wait holds the Tick's service clock, route this recheck to
/// `service_tick_deadlines` on that clock. The plain service leaves the
/// shared cursor in place. Arrange a wake or another check for later changes.
pub fn service_tick<const N: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    tick: &Tick<N, Occupancy>,
    budget: NonZeroUsize,
) -> Result<TickProgress, Error> {
    check_dispatchers(room, dispatchers)?;
    dispatchers.resident_dispatcher()?;
    with_tick(units, room, tick, |held| {
        // A finite wait appoints the mixed service. Its single-slot cursor
        // must keep making progress even when plain service calls interleave.
        let observations = held.access(&tick.state).expect("Tick");
        if observations.clock().is_some() {
            return Ok(TickProgress {
                settled: 0,
                recheck: observations.needs_service(),
            });
        }
        settle_observations::<N, 0>(held, units, room, tick, None, budget.get())
    })
}

pub(super) fn settle_observations<const N: usize, const D: usize>(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    budget: usize,
) -> Result<TickProgress, Error> {
    let mut settled = 0;
    for _ in 0..budget.min(N) {
        let observations = held.access(&tick.state).expect("Tick");
        if !observations.needs_service() {
            break;
        }
        let Some((wait, original, outcome)) = observations.probe() else {
            continue;
        };
        let clock = observations
            .service_clock(wait, original)?
            .map(|owner| {
                sign.filter(|sign| sign.identity() == owner)
                    .ok_or(Error::Gone)
            })
            .transpose()?;
        if let Some(deadline) = observations.deadline(wait, original)? {
            let sign = clock.expect("finite registration retains its service");
            let (observations, deadlines) = held
                .access_pair(&tick.state, &sign.deadlines)
                .expect("Tick and clock");
            if deadlines.tick(deadline.registration, original) != Ok(Some(wait)) {
                return Err(Error::Gone);
            }
            deadlines
                .withdraw(deadline.registration, original)
                .expect("original finite registration");
            observations
                .clear_deadline(wait, original, deadline)
                .expect("original resolved Tock");
        }
        if deliver_tick_result(held, units, room, tick, wait, original, outcome)? {
            if let Some(sign) = clock {
                held.access(&sign.deadlines)
                    .expect("original clock")
                    .finish_tick(wait);
            }
            settled += 1;
        }
    }
    Ok(TickProgress {
        settled,
        recheck: held.access(&tick.state).expect("Tick").needs_service(),
    })
}

/// Transfer the resolved Tock after its registrations have been cleaned. An
/// Ending Unit's admission was closed by the same commit that selected its End.
pub(super) fn deliver_tick_result<const N: usize>(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    wait: TickWaitId,
    original: Occupancy,
    outcome: TickOutcome,
) -> Result<bool, Error> {
    let (units, room) = held
        .access_pair(&units.state, &room.state)
        .expect("Unit and Room");
    let unit = original.unit();
    let live = match units.lifecycle(unit)? {
        Lifecycle::Live => {
            units.check_tick_result_slot(unit)?;
            true
        }
        Lifecycle::Ending => false,
        Lifecycle::Ended(_) => return Err(Error::Gone),
    };
    match room.settle_tick(original, wait) {
        Ok(()) => {
            if live {
                units.set_tick_result(unit, wait, outcome);
            }
            held.access(&tick.state)
                .expect("Tick")
                .retire(wait, original)
                .expect("original resolved Tick wait");
            Ok(true)
        }
        // The original occupancy stays in Room until its actual Vacate.
        Err(room::Error::Busy) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Withdraw an ordinary admission parked on this exact Tick. A prior winner
/// remains authoritative. Service the Tick and vacate the original occupancy
/// to release the admission; a later submission resumes the original result.
pub fn withdraw_tick<const N: usize>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_tick(units, room, tick, |held| {
        held.access(&units.state).expect("Unit").live(unit)?;
        let (room, observations) = held
            .access_pair(&room.state, &tick.state)
            .expect("Room and Tick");
        let (original, wait) = room.tick_wait(unit, admission)?;
        observations.cancel(wait, original)?;
        room.withdraw_tick(unit, admission)
            .expect("validated exact Tick admission");
        Ok(())
    })
}

/// Select terminal cancellation for a trusted Unit parked on this Tick. The
/// exact admission remains accountable through its machine leave and Tock
/// settlement. A previously resolved Tock keeps its first winner. An Ending
/// Unit discards that result; finish_end releases its original binding.
///
/// # Safety
/// The caller owns the authority to stop this exact Unit and can abandon its
/// suspended Kernel continuation at the Wait call. Its stack must hold no
/// outstanding cleanup, borrow, or independent native effect requiring that
/// continuation to resume. Keep the dispatcher and Tick service available
/// through the original departure and settlement.
pub unsafe fn stop_tick_wait<const N: usize>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_tick(units, room, tick, |held| {
        stop_wait_held(units, room, tick, unit, admission, held)
    })
}

pub(super) fn stop_wait_held<const N: usize>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    unit: UnitId,
    admission: AdmissionId,
    held: &mut TurnAccess<'_>,
) -> Result<(), Error> {
    let (room_state, observations) = held
        .access_pair(&room.state, &tick.state)
        .expect("Room and Tick");
    let (original, wait) = room_state.tick_wait(unit, admission)?;
    observations.check_wait(wait, original)?;
    held.access(&units.state)
        .expect("Unit")
        .begin_end(unit, End::Cancelled)?;
    let (room, observations) = held
        .access_pair(&room.state, &tick.state)
        .expect("Room and Tick");
    observations.cancel(wait, original).expect("original Tock");
    room.withdraw_tick(unit, admission)
        .expect("original parked admission");
    Ok(())
}
