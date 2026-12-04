//! Bounded source, deadline and native Room settlement.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        nest::mapping::projection::PROJECTION_TURNS,
        pend::{self, MAX_DEPTH},
        room::{AdmissionId, Occupancy, Room},
        sign::{DEADLINE_MEMBER, Member, ObservationId, Sign, WaitOutcome},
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
    DeadlineError, DeadlineProgress, Stop, check_dispatchers,
    control::{authorize, prior_stop},
    observed::deliver_result,
    wait::{program_deadlines, settle_observed_deadlines},
};
use super::{Error, Link, Source, UnitPool, WaitSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaitProgress {
    pub settled: usize,
    /// A decided Tock still owes source or Room settlement. Quiet waits also
    /// need periodic service for source changes or ancestor revocation.
    pub recheck: bool,
}

/// Drive source candidates and the exact Room settlement with bounded work.
pub fn service_waits<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    set: &WaitSet<C, M, T, Q, W>,
    budget: NonZeroUsize,
) -> Result<WaitProgress, Error> {
    check_dispatchers(room, dispatchers)?;
    dispatchers.resident_dispatcher()?;
    progress::<C, M, T, Q, W, 0>(units, room, set, None, budget.get())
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
    const T: usize,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    set: &WaitSet<C, M, T, Q, W>,
    sign: &Sign<'_, D, Occupancy>,
    timer: &mut R,
    budget: NonZeroUsize,
) -> Result<DeadlineProgress, DeadlineError<R::Failure>> {
    let service = || -> Result<(), Error> {
        check_dispatchers(room, dispatchers)?;
        let (processor, _) = dispatchers.resident_dispatcher()?;
        if processor.get() != sign.clock.processor() {
            return Err(Error::Timing);
        }
        set.with_turn(units, room, Some(sign), |held| {
            check_index(held, set, sign)?;
            settle_observed_deadlines(
                held,
                room,
                sign,
                budget.get(),
                |held, wait, original, deadline, lower| {
                    let tocks = &mut held.access(&set.state).expect("Tock owner").tocks;
                    tocks.expire(wait, original, deadline, lower)?;
                    tocks
                        .clear_deadline(wait, original, deadline)
                        .expect("original comparison");
                    tocks.release_member(
                        Member {
                            wait,
                            index: DEADLINE_MEMBER,
                        },
                        original,
                    );
                    Ok(())
                },
            )
        })
    };
    service().map_err(DeadlineError::Execution)?;
    let progress =
        progress(units, room, set, Some(sign), budget.get()).map_err(DeadlineError::Execution)?;
    let (next, due) = set
        .with_turn(units, room, Some(sign), |held| {
            check_index(held, set, sign)?;
            let deadlines = held.access(&sign.deadlines).expect("Sign");
            Ok((deadlines.earliest(), deadlines.due().is_some()))
        })
        .map_err(DeadlineError::Execution)?;
    let timer = program_deadlines(sign, timer, next, due)?;
    Ok(match timer {
        DeadlineProgress::Idle | DeadlineProgress::Armed if progress.recheck => {
            DeadlineProgress::Recheck
        }
        other => other,
    })
}

fn progress<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    budget: usize,
) -> Result<WaitProgress, Error> {
    room.check_scope(units.scope)?;
    let mut settled = 0;
    for _ in 0..budget.min(C.saturating_mul(M.max(1))) {
        let candidate = set.state.acquire(|state| {
            state.check_scope(units.scope)?;
            let Some((wait, original)) = state.tocks.active() else {
                return Ok(None);
            };
            let roster = &mut state.routes[wait.slot()];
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
                .then(|| roster.links[index].expect("original source route"));
            let decided = state
                .tocks
                .decision(wait, original)
                .expect("original Tock")
                .is_some();
            Ok::<_, Error>(Some((member, original, link, decided)))
        })??;
        let Some((member, original, link, decided)) = candidate else {
            continue;
        };
        let selected = match link {
            Some(link) => service_source(set, member, original, link, decided)?,
            None => false,
        };
        if decided || selected {
            settled += usize::from(settle(units, room, set, sign, member.wait, original)?);
        }
    }
    let recheck = set
        .state
        .acquire(|state| state.tocks.needs_service(false))?;
    Ok(WaitProgress { settled, recheck })
}

fn service_source<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
>(
    set: &WaitSet<C, M, T, Q, W>,
    member: Member,
    original: Occupancy,
    link: Link<T, Q, W>,
    decided: bool,
) -> Result<bool, Error> {
    let still_linked = || {
        set.state
            .acquire(|state| state.tocks.includes(member, original) == Ok(true))
    };
    let grant = match link.source.locate(link.local, member) {
        Ok(grant) => grant,
        Err(Error::Gone) if !still_linked()? => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut workspace = TurnWorkspace::<{ 1 + PROJECTION_TURNS + MAX_DEPTH }>::new();
    let mut plan = workspace.plan();
    plan.insert(&set.state).expect("Tock owner");
    link.source.plan(&mut plan);
    if let Some(grant) = grant {
        if let Err(error) = grant.plan_admission(&mut plan) {
            return if still_linked()? {
                Err(error.into())
            } else {
                Ok(false)
            };
        }
    }
    let mut probe = None;
    if !decided {
        match link.source.probe(&mut plan, &mut probe) {
            Ok(()) => {}
            Err(Error::Busy) => return Ok(false),
            Err(_) if !still_linked()? => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    plan.acquire(TurnMode::Slow, |held| {
        let tocks = &mut held.access(&set.state).expect("Tock owner").tocks;
        if tocks.includes(member, original) != Ok(true) {
            return Ok(false);
        }
        let decided = tocks.decision(member.wait, original)?.is_some();
        link.source.check_link(held, link.local, member, grant)?;
        if !decided {
            let authority = grant.map(|grant| grant.check_admission(held)).transpose();
            let candidate = match authority {
                Ok(_) => match link.source.condition(held, probe.as_ref()) {
                    Err(Error::Gone) if matches!(link.source, Source::Memory(_)) => {
                        Some(WaitOutcome::SourceShut)
                    }
                    Err(Error::Busy) if matches!(link.source, Source::Memory(_)) => {
                        return Ok(false);
                    }
                    outcome => outcome?,
                },
                Err(pend::Error::Revoked) => Some(WaitOutcome::Cancelled),
                Err(error) => return Err(error.into()),
            };
            let Some(outcome) = candidate else {
                return Ok(false);
            };
            held.access(&set.state)
                .expect("Tock")
                .tocks
                .select_member(member, original, outcome)?;
        }
        link.source.retire(held, link.local, member, grant);
        let state = held.access(&set.state).expect("Tock owner");
        state.tocks.release_member(member, original);
        let route = &mut state.routes[member.wait.slot()].links[usize::from(member.index)];
        assert!(route.take().is_some_and(|route| route.local == link.local));
        Ok(true)
    })?
}

fn settle<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    wait: ObservationId,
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
                state.tocks.release_member(
                    Member {
                        wait,
                        index: DEADLINE_MEMBER,
                    },
                    original,
                );
            }
        }
        let state = held.access(&set.state).expect("Tock owner");
        let Some((result, true)) = state.tocks.decision(wait, original)? else {
            return Ok(false);
        };
        if !deliver_result(held, units, room, wait, original, result, None)? {
            return Ok(false);
        }
        let state = held.access(&set.state).expect("Tock owner");
        state.tocks.retire(wait, original).expect("settled Tock");
        state.routes[wait.slot()].len = 0;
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
pub fn withdraw_wait<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    cancel(units, room, set, unit, admission, false)
}

/// Select terminal cancellation while retaining settlement of the original Tock.
///
/// # Safety
/// The trusted caller owns STOP and may abandon the parked continuation.
pub unsafe fn stop_wait<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    cancel(units, room, set, unit, admission, true)
}

/// Stop a terminal-safe Unit parked on this exact Tock supply using its STOP grant.
/// The original dispatcher still settles the native leave and source registrations.
pub fn stop_wait_with_permit<
    'a,
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
    admission: AdmissionId,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    room.check_scope(units.scope)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ 3 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = work.plan();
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

fn cancel<const C: usize, const M: usize, const T: usize, const Q: usize, const W: usize>(
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
    unit: UnitId,
    admission: AdmissionId,
    stop: bool,
) -> Result<(), Error> {
    set.with_turn::<0, _>(units, room, None, |held| {
        cancel_held(held, units, room, set, unit, admission, stop)
    })
}

fn cancel_held<const C: usize, const M: usize, const T: usize, const Q: usize, const W: usize>(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    set: &WaitSet<C, M, T, Q, W>,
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

pub(super) fn check_index<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M, T, Q, W>,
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
