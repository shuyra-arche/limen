//! Bounded source, deadline and native Room settlement.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        nest::projection::{PROJECTION_PINS, PROJECTION_TURNS},
        pend::{self, CHAIN_TURNS, HOLDING_PINS},
        room::{AdmissionId, Occupancy, Room},
        sign::{Member, Sign, TockId, WaitOutcome},
        unit::{End, UnitId, UnitPermit, UnitRights},
    },
    cross::{HoldingSource, holding::CAGE_HOLDING_TURNS},
    metal::{
        interrupt::treaty::Reminder,
        processor::treaty::DispatchSet,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

use super::super::{
    DeadlineError, DeadlineProgress, Stop, check_dispatchers, control::authorize, stop::prior_stop,
};
use super::{
    Error, LinkLocator, UnitPool, WaitSet,
    deadline::{program_deadlines, settle_observed_deadlines},
    park::deliver_result,
};

// Evidence-only error attribution. Never merge into the production tree.
pub(super) fn trace_gone<T>(stage: &'static str, result: Result<T, Error>) -> Result<T, Error> {
    #[cfg(limen_target)]
    if matches!(&result, Err(Error::Gone)) {
        crate::metal::platform::boot::treaty::write(stage);
    }
    #[cfg(not(limen_target))]
    let _ = stage;
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaitProgress {
    pub settled: usize,
    /// A decided Tock still owes settlement, or a plain pass found finite
    /// waits belonging to the original clock. Drive the paired deadline
    /// service in the latter case. Quiet waits also need periodic service.
    pub recheck: bool,
}

/// Drive source candidates and the exact Room settlement with bounded work.
pub fn service_waits<const C: usize, const M: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    set: &WaitSet<C, M>,
    budget: NonZeroUsize,
) -> Result<WaitProgress, Error> {
    check_dispatchers(room, dispatchers)?;
    dispatchers.resident_processor()?;
    progress::<C, M, 0>(units, room, set, None, budget.get())
}

/// Drive this WaitSet, pure deadlines, and their original local reminder.
///
/// # Safety
/// The comparator and its receiver must belong exclusively to this Sign.
/// Complete pending native interrupt effects through that original receiver.
pub unsafe fn service_wait_deadlines<
    R: Reminder,
    const C: usize,
    const M: usize,
    const D: usize,
>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    set: &WaitSet<C, M>,
    sign: &Sign<'_, D, Occupancy>,
    timer: &mut R,
    budget: NonZeroUsize,
) -> Result<DeadlineProgress, DeadlineError<R::Failure>> {
    settle_wait_deadlines(units, room, dispatchers, set, sign, budget)
        .map_err(DeadlineError::Execution)?
        .program(sign, timer, None)
}

pub(in crate::cross::execution) struct DeadlineWork {
    pub(in crate::cross::execution) next: Option<u64>,
    due: bool,
    recheck: bool,
}

impl DeadlineWork {
    pub(in crate::cross::execution) fn program<R: Reminder, const D: usize>(
        self,
        sign: &Sign<'_, D, Occupancy>,
        timer: &mut R,
        dispatch: Option<u64>,
    ) -> Result<DeadlineProgress, DeadlineError<R::Failure>> {
        let next = self.next.into_iter().chain(dispatch).min();
        let timer = program_deadlines(sign, timer, next, self.due)?;
        Ok(match timer {
            DeadlineProgress::Idle | DeadlineProgress::Armed if self.recheck => {
                DeadlineProgress::Recheck
            }
            other => other,
        })
    }
}

pub(in crate::cross::execution) fn settle_wait_deadlines<
    const C: usize,
    const M: usize,
    const D: usize,
>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    set: &WaitSet<C, M>,
    sign: &Sign<'_, D, Occupancy>,
    budget: NonZeroUsize,
) -> Result<DeadlineWork, Error> {
    check_dispatchers(room, dispatchers)?;
    let processor = dispatchers.resident_processor()?;
    if processor.get() != sign.clock.processor() {
        return Err(Error::Timing);
    }
    set.with_turn(units, room, Some(sign), |held| {
        check_index(held, set, sign)?;
        trace_gone("TRACE D: observed deadline pass Gone\n", settle_observed_deadlines(
            held,
            room,
            sign,
            budget.get(),
            |held, wait, original, deadline, lower| {
                let tocks = &mut held.access(&set.state).expect("Tock owner").tocks;
                trace_gone("TRACE D: deadline expire Gone\n", tocks.expire(wait, original, deadline, lower).map_err(Error::from))?;
                tocks
                    .clear_deadline(wait, original, deadline)
                    .expect("original comparison");
                Ok(())
            },
        ))
    })?;
    let progress = trace_gone("TRACE D: source progress Gone\n", progress(units, room, set, Some(sign), budget.get()))?;
    let (next, due) = set.with_turn(units, room, Some(sign), |held| {
        check_index(held, set, sign)?;
        let deadlines = held.access(&sign.deadlines).expect("Sign");
        Ok((deadlines.earliest(), deadlines.due().is_some()))
    })?;
    Ok(DeadlineWork {
        next,
        due,
        recheck: progress.recheck,
    })
}

fn progress<const C: usize, const M: usize, const D: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    budget: usize,
) -> Result<WaitProgress, Error> {
    room.check_scope(units.scope)?;
    let mut settled = 0;
    let mut deferred = false;
    for _ in 0..budget.min(C.saturating_mul(M.max(1))) {
        let candidate = set.state.acquire(|state| {
            state.check_scope(units.scope)?;
            let Some((wait, original)) = state.tocks.active(sign.map(Sign::identity)) else {
                return Ok(None);
            };
            let roster = &mut state.rosters[wait.slot()];
            let index = roster.cursor;
            roster.cursor = (index + 1) % roster.len;
            let member = Member {
                wait,
                index: index as u8,
            };
            let link = state
                .tocks
                .includes(member, original)
                .expect("original Tock")
                .then(|| {
                    roster.links[index]
                        .as_ref()
                        .expect("original source route")
                        .locator()
                });
            let decided = state
                .tocks
                .decision(wait, original)
                .expect("original Tock")
                .is_some();
            Ok::<_, Error>(Some((member, original, link, decided, roster.len == 1)))
        })??;
        let Some((member, original, link, decided, single)) = candidate else {
            continue;
        };
        let selected = match link {
            Some(link) => {
                // A lone Tick or Copy PULL retains its registration through
                // the original departure. Vacate is monotonic while this
                // exact Tock is live; service_source rechecks its member.
                let retire = !single
                    || !link.retains_single_departure()
                    || room
                        .state
                        .acquire(|room| room.observation_departed(original, member.wait))?;
                match service_source(set, member, original, link, decided, retire) {
                    Ok(selected) => selected,
                    // Busy consumes this attempt, but cannot pin either cursor.
                    Err(Error::Busy) => {
                        deferred = true;
                        false
                    }
                    Err(error) => return Err(error),
                }
            }
            None => false,
        };
        if decided || selected {
            match settle(units, room, set, sign, member.wait, original) {
                Ok(done) => settled += usize::from(done),
                Err(Error::Busy) => deferred = true,
                Err(error) => return Err(error),
            }
        }
    }
    let recheck = set.state.acquire(|state| {
        state.tocks.needs_service() || (sign.is_none() && state.tocks.clock().is_some())
    })?;
    Ok(WaitProgress {
        settled,
        recheck: recheck || deferred,
    })
}

fn service_source<const C: usize, const M: usize>(
    set: &WaitSet<C, M>,
    member: Member,
    original: Occupancy,
    link: LinkLocator,
    decided: bool,
    retire: bool,
) -> Result<bool, Error> {
    let still_linked = || {
        set.state
            .acquire(|state| state.tocks.includes(member, original) == Ok(true))
    };
    if !decided {
        match trace_gone("TRACE D: source service Gone\n", link.service(member)) {
            Ok(()) => {}
            Err(Error::Gone) if !still_linked()? => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    let grant = match trace_gone("TRACE D: source locate Gone\n", link.locate(member)) {
        Ok(grant) => grant,
        Err(Error::Gone) if !still_linked()? => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut workspace = TurnWorkspace::<{ 1 + PROJECTION_TURNS + CHAIN_TURNS }>::new();
    let mut pins = [const { None }; PROJECTION_PINS + HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    plan.insert(&set.state).expect("Tock owner");
    trace_gone("TRACE D: source plan Gone\n", link.plan(&mut plan))?;
    if let Some(grant) = grant {
        if let Err(error) = grant.plan_admission(&mut plan) {
            return if still_linked()? {
                trace_gone("TRACE D: Pend admission plan Gone\n", Err(error.into()))
            } else {
                Ok(false)
            };
        }
    }
    let mut probe = None;
    if !decided {
        match link.probe(&mut plan, &mut probe) {
            Ok(()) => {}
            Err(Error::Busy) => return Ok(false),
            Err(_) if !still_linked()? => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    plan.acquire(TurnMode::Slow, |held| {
        let state = held.access(&set.state).expect("Tock owner");
        if state.tocks.includes(member, original) != Ok(true) {
            return Ok(false);
        }
        let route = &state.rosters[member.wait.slot()].links[usize::from(member.index)];
        if !route
            .as_ref()
            .is_some_and(|route| route.locator().same(&link))
        {
            return Err(Error::Gone);
        }
        let decided = state.tocks.decision(member.wait, original)?.is_some();
        let tock_use = state.tocks.use_target(member.wait);
        trace_gone("TRACE D: exact linked use Gone\n", link.check(held, member, grant, tock_use))?;
        if !decided {
            let authority = grant.map(|grant| grant.check_admission(held)).transpose();
            let candidate = match authority {
                Ok(_) => trace_gone("TRACE D: source condition Gone\n", link.condition(held, probe.as_ref()))?,
                Err(pend::Error::Revoked) => Some(WaitOutcome::Cancelled),
                Err(error) => return Err(error.into()),
            };
            let Some(outcome) = candidate else {
                return Ok(false);
            };
            trace_gone("TRACE D: select member Gone\n", held.access(&set.state)
                .expect("Tock")
                .tocks
                .select_member(member, original, outcome).map_err(Error::from))?;
        }
        if !retire {
            return Ok(true);
        }
        let state = held.access(&set.state).expect("Tock owner");
        let route = state.rosters[member.wait.slot()].links[usize::from(member.index)]
            .take()
            .expect("validated original source route");
        route.retire(held, member, grant);
        held.access(&set.state)
            .expect("Tock owner")
            .tocks
            .release_member(member, original);
        Ok(true)
    })?
}

fn settle<const C: usize, const M: usize, const D: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    wait: TockId,
    original: Occupancy,
) -> Result<bool, Error> {
    set.with_turn(units, room, sign, |held| {
        let tocks = &mut held.access(&set.state).expect("Tock owner").tocks;
        let Ok(Some(_)) = tocks.decision(wait, original) else {
            return Ok(false);
        };
        let clock = tocks.service_clock(wait, original)?;
        if let Some(clock) = clock {
            let Some(sign) = sign.filter(|sign| sign.identity() == clock) else {
                return Ok(false);
            };
            if let Some(deadline) = tocks.deadline(wait, original)? {
                let (state, deadlines) = held
                    .access_pair(&set.state, &sign.deadlines)
                    .expect("Tock and Sign");
                assert_eq!(
                    deadlines.observation(deadline.registration, original),
                    Ok(Some(wait))
                );
                deadlines
                    .withdraw(deadline.registration, original)
                    .expect("original deadline");
                state
                    .tocks
                    .clear_deadline(wait, original, deadline)
                    .expect("resolved Tock");
            }
        }
        let state = held.access(&set.state).expect("Tock owner");
        let Some((result, true)) = state.tocks.decision(wait, original)? else {
            return Ok(false);
        };
        if !trace_gone("TRACE D: Room delivery Gone\n", deliver_result(held, units, room, wait, original, result))? {
            return Ok(false);
        }
        let state = held.access(&set.state).expect("Tock owner");
        state.tocks.retire(wait, original).expect("settled Tock");
        state.rosters[wait.slot()].len = 0;
        if !state.tocks.has_waits() {
            state.scope = None;
        }
        if clock.is_some() {
            held.access(&sign.expect("original Sign").deadlines)
                .expect("Sign")
                .finish_observation(wait);
        }
        Ok(true)
    })
}

/// Withdraw the exact parked admission. The original wait result survives
/// for a later submission of the same Unit.
pub fn withdraw_wait<const C: usize, const M: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    cancel(units, room, set, unit, admission, false)
}

/// Select terminal cancellation while retaining settlement of the original Tock.
///
/// # Safety
/// The trusted caller owns STOP and may abandon the parked continuation.
pub unsafe fn stop_wait<const C: usize, const M: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    cancel(units, room, set, unit, admission, true)
}

/// Stop a terminal-safe Unit parked on this exact Tock supply using its STOP grant.
/// The original dispatcher still settles the native leave and source registrations.
pub fn stop_wait_with_permit<'a, const C: usize, const M: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    admission: AdmissionId,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    room.check_scope(units.scope)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ 3 + CAGE_HOLDING_TURNS }>::new();
    let mut pins = [const { None }; CAGE_HOLDING_TURNS];
    let mut plan = work.plan_with_pins(&mut pins);
    set.plan::<0>(&mut plan, units, room, None);
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, UnitRights::STOP)?;
        let pool = held.access(&units.state).expect("Unit");
        if let Some(prior) = prior_stop(pool.lifecycle(unit)?) {
            return Ok(prior);
        }
        if !pool.live(unit)?.0.stoppable {
            return Err(Error::Unsupported);
        }
        cancel_held(held, units, room, set, unit, admission, true)?;
        Ok(Stop::Selected)
    })?
}

fn cancel<const C: usize, const M: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    unit: UnitId,
    admission: AdmissionId,
    stop: bool,
) -> Result<(), Error> {
    set.with_turn::<0, _>(units, room, None, |held| {
        cancel_held(held, units, room, set, unit, admission, stop)
    })
}

fn cancel_held<const C: usize, const M: usize>(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M>,
    unit: UnitId,
    admission: AdmissionId,
    stop: bool,
) -> Result<(), Error> {
    let (original, wait) = held
        .access(&room.state)
        .expect("Room")
        .observation_wait(unit, admission)?;
    if wait.owner() != set.identity() {
        return Err(Error::Gone);
    }
    held.access(&set.state)
        .expect("Tock owner")
        .tocks
        .check_wait(wait, original)?;
    let units = held.access(&units.state).expect("Unit");
    if stop {
        units.begin_end(unit, End::Cancelled)?;
    } else {
        units.live(unit)?;
    }
    held.access(&set.state)
        .expect("Tock owner")
        .tocks
        .cancel(wait, original)
        .expect("preflighted Tock");
    held.access(&room.state)
        .expect("Room")
        .withdraw_observation(original, wait)
        .expect("original admission");
    Ok(())
}

pub(super) fn check_index<const C: usize, const M: usize, const D: usize>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M>,
    sign: &Sign<'_, D, Occupancy>,
) -> Result<(), Error> {
    let (state, deadlines) = held
        .access_pair(&set.state, &sign.deadlines)
        .expect("Tock and Sign");
    if !deadlines.accepts_owner(set.identity())
        || state
            .tocks
            .clock()
            .is_some_and(|owner| owner != sign.identity())
    {
        return Err(Error::Busy);
    }
    Ok(())
}
