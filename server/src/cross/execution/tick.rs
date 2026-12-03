//! Direct observation of a trusted or LISTEN-authorized Tick from a cooperative Unit.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        pend::{self, MAX_DEPTH, Registration},
        room::{self, AdmissionId, LeaveDestination, Occupancy, Room},
        sign::{
            GrantError, Sign, SignPermit, SignRights, Tick, TickArm, TickDeadline, TickError,
            TickOutcome, TickWaitId,
        },
        unit::{End, Lifecycle, Queue, UnitId},
    },
    cross::holding::{Admission, CAGE_HOLDING_TURNS},
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{DispatchSet, ProcessorId},
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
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
            TickError::Denied => Self::Denied,
        }
    }
}

impl From<GrantError> for Error {
    fn from(error: GrantError) -> Self {
        match error {
            GrantError::Tick(error) => error.into(),
            GrantError::Pend(error) => error.into(),
            GrantError::Rights => Self::Denied,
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
    plan_tick(&mut plan, units, room, tick, sign);
    plan.acquire(TurnMode::Slow, operation)?
}

fn plan_tick<'a, const N: usize, const D: usize>(
    plan: &mut TurnPlan<'a, '_>,
    units: &'a UnitPool,
    room: &'a Room,
    tick: &'a Tick<N, Occupancy>,
    sign: Option<&'a Sign<'_, D, Occupancy>>,
) {
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&tick.state).expect("Tick and its observations");
    if let Some(sign) = sign {
        plan.insert(&sign.deadlines).expect("deadline index");
    }
}

#[inline(never)]
fn with_listen<const N: usize, const D: usize, R>(
    current: &Current,
    tick: &Tick<N, Occupancy>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    source: &Admission<SignPermit>,
    operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    current.room.check_scope(current.units.scope)?;
    let mut workspace = TurnWorkspace::<{ 4 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = workspace.plan();
    plan_tick(&mut plan, current.units, current.room, tick, sign);
    source.plan(&mut plan)?;
    plan.acquire(TurnMode::Slow, operation)?
}

pub(super) fn wait<const N: usize, const D: usize>(
    current: &Current,
    tick: &'static Tick<N, Occupancy>,
    limit: Option<(&'static Sign<'static, D, Occupancy>, Deadline<'_>)>,
    source: Option<&Admission<SignPermit>>,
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
    let publish = |held: &mut TurnAccess<'_>| {
        let listener = if let Some(source) = source {
            let holding = source.holding(held)?;
            let permit = holding.resolve(held)?;
            held.access(&tick.state)
                .expect("Tick")
                .authorize(permit, SignRights::LISTEN)?;
            Some(holding)
        } else {
            held.access(&tick.state).expect("Tick").check_trusted()?;
            None
        };
        let units = held.access(&current.units.state).expect("Unit");
        units.check_wait_result_slot(unit)?;
        let (binding, continuation) = units.live(unit)?;
        if binding.queue != Queue::Ordinary {
            return Err(Error::Unsupported);
        }
        if finite.is_some() && binding.affinity != Some(ProcessorId::new(original.processor())) {
            return Err(Error::Unsupported);
        }
        held.access(&current.room.state)
            .expect("Room")
            .check_tick_arm(original)?;
        if let Some((sign, count)) = finite {
            let (observations, deadlines) = held
                .access_pair(&tick.state, &sign.deadlines)
                .expect("Tick and clock");
            if let Some(outcome) = observations.immediate()? {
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
        let arm = held.access(&tick.state).expect("Tick").arm(original)?;
        if let TickArm::Armed(wait) = arm {
            let mut prepare = || -> Result<_, Error> {
                let grant = listener
                    .map(|holding| {
                        let target = held.access(&tick.state).expect("Tick").use_target(wait);
                        holding.prepare_use(held, target)
                    })
                    .transpose()?;
                held.access(&current.room.state)
                    .expect("Room")
                    .request_leave(original, LeaveDestination::Tick(wait))?;
                Ok(grant)
            };
            match prepare() {
                Ok(Some(prepared)) => {
                    let grant = prepared.publish(held);
                    held.access(&tick.state)
                        .expect("Tick")
                        .bind_grant(wait, original, grant);
                }
                Ok(None) => {}
                Err(error) => {
                    held.access(&tick.state)
                        .expect("Tick")
                        .unarm(wait, original)
                        .expect("unpublished Tick wait");
                    return Err(error);
                }
            }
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
    };
    let sign = finite.map(|(sign, _)| sign);
    let (arm, continuation) = if let Some(source) = source {
        with_listen(current, tick, sign, source, publish)?
    } else {
        with_tick_index(current.units, current.room, tick, sign, publish)?
    };

    match arm {
        TickArm::Immediate(outcome) => Ok(outcome),
        TickArm::Armed(wait) => {
            // Arm published the precise leave target. Only Settle, after the
            // actual departure, can put the outcome in this Unit's continuation.
            unsafe { running.local.leave(original, continuation) };
            current.resume_with(|units| units.take_tick_result(unit, wait))
        }
    }
}

/// Outcome of one bounded pass over this Tick's registrations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickProgress {
    /// Waits settled during this call, including those discarded for an Ending Unit.
    pub settled: usize,
    /// A source notification or selected result still needs delivery.
    /// A quiet registered LISTEN continues to require periodic service even
    /// when this is false, since ancestor revocation need not notify this CPU.
    pub recheck: bool,
}

/// Visit up to `budget` Tick slots from the Tick's retained cursor. A resolved
/// wait remains discoverable until Room has consumed its real machine leave.
/// Retry `recheck` after progressing outstanding departures. While a finite
/// wait holds the Tick's service clock, route this recheck to
/// `service_tick_deadlines` on that clock. The plain service leaves the
/// shared cursor in place. Periodically service authorized waits even while
/// quiet: revocation need not raise the Tick or its comparator. A pass rechecks
/// up to `budget` grant-index entries and `budget` waiting positions. A
/// waiting branch's full ancestry must fit the Executor.
pub fn service_tick<const N: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    tick: &Tick<N, Occupancy>,
    budget: NonZeroUsize,
) -> Result<TickProgress, Error> {
    check_dispatchers(room, dispatchers)?;
    dispatchers.resident_dispatcher()?;
    settle_observations::<N, 0>(units, room, tick, None, budget.get())
}

pub(super) fn settle_observations<const N: usize, const D: usize>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    budget: usize,
) -> Result<TickProgress, Error> {
    room.check_scope(units.scope)?;
    tick.service_grants(budget)?;
    let mut settled = 0;
    for _ in 0..budget.min(N) {
        let candidate = tick.state.acquire(|observations| {
            if let Some(clock) = observations.clock()
                && sign.is_none_or(|sign| sign.identity() != clock)
            {
                // Only the mixed dispatcher drives this cursor until its last
                // finite Tock is delivered. Plain calls cannot starve it.
                return None;
            }
            observations.candidate()
        })?;
        let Some((wait, original, grant)) = candidate else {
            continue;
        };
        let deliver = |held: &mut TurnAccess<'_>| {
            let current = held.access(&tick.state).expect("Tick");
            if current.grant(wait, original) != Ok(grant) {
                // Another service settled this exact wait during planning.
                return Ok(false);
            }
            if let Some(clock) = current.clock()
                && sign.is_none_or(|sign| sign.identity() != clock)
            {
                return Ok(false);
            }
            let clock = current
                .service_clock(wait, original)?
                .map(|owner| {
                    sign.filter(|sign| sign.identity() == owner)
                        .ok_or(Error::Gone)
                })
                .transpose()?;
            let deadline = current.deadline(wait, original)?;
            if let Some(grant) = grant {
                match grant.check_admission(held) {
                    Ok(()) => {}
                    Err(pend::Error::Revoked) => {
                        held.access(&tick.state)
                            .expect("Tick")
                            .cancel(wait, original)?;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            let Some(outcome) = held
                .access(&tick.state)
                .expect("Tick")
                .resolve_level(wait, original)?
            else {
                return Ok(false);
            };
            if let Some(deadline) = deadline {
                let sign = clock.expect("finite registration retains its service");
                let (current, deadlines) = held
                    .access_pair(&tick.state, &sign.deadlines)
                    .expect("Tick and clock");
                if deadlines.tick(deadline.registration, original) != Ok(Some(wait)) {
                    return Err(Error::Gone);
                }
                deadlines
                    .withdraw(deadline.registration, original)
                    .expect("original finite registration");
                current
                    .clear_deadline(wait, original, deadline)
                    .expect("original resolved Tock");
            }
            if !deliver_tick_result(held, units, room, tick, wait, original, outcome)? {
                return Ok(false);
            }
            if let Some(sign) = clock {
                held.access(&sign.deadlines)
                    .expect("original clock")
                    .finish_tick(wait);
            }
            Ok(true)
        };
        let delivered = if let Some(grant) = grant {
            // Plan only this listener's branch. Different registrations need
            // neither the same holder nor a workspace growing with Tick size.
            match with_registration(units, room, tick, sign, grant, deliver) {
                Err(_)
                    if tick
                        .state
                        .acquire(|current| current.grant(wait, original))?
                        == Err(TickError::Gone) =>
                {
                    false
                }
                result => result?,
            }
        } else {
            with_tick_index(units, room, tick, sign, deliver)?
        };
        settled += usize::from(delivered);
    }
    Ok(TickProgress {
        settled,
        recheck: tick.state.acquire(|current| current.needs_service())?,
    })
}

#[inline(never)]
fn with_registration<const N: usize, const D: usize, R>(
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    grant: Registration,
    operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    let mut workspace = TurnWorkspace::<{ 4 + MAX_DEPTH }>::new();
    let mut plan = workspace.plan();
    plan_tick(&mut plan, units, room, tick, sign);
    grant.plan_admission(&mut plan)?;
    plan.acquire(TurnMode::Slow, operation)?
}

/// Transfer the resolved Tock after its registrations have been cleaned. An
/// Ending Unit's admission was closed by the same commit that selected its End.
fn deliver_tick_result<const N: usize>(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    tick: &Tick<N, Occupancy>,
    wait: TickWaitId,
    original: Occupancy,
    outcome: TickOutcome,
) -> Result<bool, Error> {
    let grant = held
        .access(&tick.state)
        .expect("Tick")
        .grant(wait, original)?;
    let pool = held.access(&units.state).expect("Unit");
    let unit = original.unit();
    let live = match pool.lifecycle(unit)? {
        Lifecycle::Live => {
            pool.check_wait_result_slot(unit)?;
            true
        }
        Lifecycle::Ending => false,
        Lifecycle::Ended(_) => return Err(Error::Gone),
    };
    match held
        .access(&room.state)
        .expect("Room")
        .settle_tick(original, wait)
    {
        Ok(()) => {
            if let Some(grant) = grant {
                grant
                    .unregister(held)
                    .expect("original retained LISTEN use");
            }
            if live {
                held.access(&units.state)
                    .expect("Unit")
                    .set_tick_result(unit, wait, outcome);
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
