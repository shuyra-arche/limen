//! Joint admission of every source, the original Tock and its Room Park.

use {
    crate::{
        basis::{
            pend::UseTarget,
            room::{Class, LeaveDestination, Occupancy, Room},
            sign::{Decision, Member, ObservationDeadline, Sign, TockId, WaitOutcome, WaitResult},
        },
        utils::sync::treaty::{TurnAccess, TurnMode},
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{Continuation, ProcessorId},
    },
};

use super::{Candidate, Error, SOURCES, Scratch, WaitSet, WaitSource};
use crate::cross::continuation::Current;

impl Current {
    /// Wait on 1 to 32 distinct sources using the given resident Tock supply.
    /// Arm protects each source, each distinct grant chain, Tock, Room and Unit
    /// together. Provision the dispatcher's actual Turn nodes for this set.
    ///
    /// # Safety
    /// Keep the original WaitSet and dispatcher serviceable, with a wake or
    /// periodic service independent of the waiting Unit. Exclude native stop
    /// and fault windows during Arm and the cooperative switch. Live values
    /// of a migratable Unit must permit resumption on a compatible Executor.
    pub unsafe fn wait_any<'a, const C: usize, const M: usize>(
        &self,
        set: &'static WaitSet<C, M>,
        sources: &[WaitSource<'a>],
    ) -> Result<WaitResult, Error> {
        wait::<C, M, 0>(self, set, sources, None)
    }

    /// Add an absolute deadline in the original local clock to a direct wait.
    ///
    /// # Safety
    /// Uphold the service and switch contract of `wait_any`. Keep the original
    /// Sign and dedicated comparator serviceable through settlement.
    pub unsafe fn wait_any_until<'a, const C: usize, const M: usize, const D: usize>(
        &self,
        set: &'static WaitSet<C, M>,
        sources: &[WaitSource<'a>],
        sign: &'static Sign<'static, D, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<WaitResult, Error> {
        wait(self, set, sources, Some((sign, deadline)))
    }
}

#[inline(never)]
fn wait<'a, const C: usize, const M: usize, const D: usize>(
    current: &Current,
    set: &'static WaitSet<C, M>,
    sources: &[WaitSource<'a>],
    deadline: Option<(&'static Sign<'static, D, Occupancy>, Deadline<'_>)>,
) -> Result<WaitResult, Error> {
    let running = current.running()?;
    running.check_wait()?;
    let original = running.occupancy;
    current.room.check_scope(current.units.scope)?;
    let finite = deadline
        .map(|(sign, deadline)| {
            let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
            if count == u64::MAX || original.processor() != sign.clock.processor() {
                return Err(Error::Timing);
            }
            Ok((sign, count))
        })
        .transpose()?;
    if sources.is_empty() {
        return Err(Error::State);
    }
    if sources.len() > M.min(SOURCES) {
        return Err(Error::Capacity);
    }
    let mut preparation = set.preparation.reserve()?;
    let Scratch {
        candidates,
        len,
        workspace,
        pins,
    } = preparation.storage();
    for source in sources {
        let (earlier, vacant) = candidates.split_at_mut(*len);
        source.discover(current.units, &mut vacant[0].pending)?;
        *len += 1;
        let candidate = vacant[0]
            .pending
            .as_ref()
            .expect("discovered source")
            .source();
        if earlier
            .iter()
            .filter_map(|entry| entry.pending.as_ref())
            .any(|original| candidate.same(&original.source()))
        {
            return Err(Error::State);
        }
    }
    let mut plan = workspace.plan_with_pins(pins.as_flattened_mut());
    set.plan(
        &mut plan,
        current.units,
        current.room,
        finite.map(|(sign, _)| sign),
    );
    for candidate in &mut candidates[..*len] {
        let source = candidate.pending.as_ref().expect("discovered source");
        source.plan(&mut plan)?;
        source
            .source()
            .probe(&mut plan, &mut candidate.projection)?;
    }

    let arm = plan.acquire(TurnMode::Slow, |held| {
        held.access(&set.state)
            .expect("Tock owner")
            .check_scope(current.units.scope)?;
        let continuation = check_arm(held, current, original, finite.is_some())?;
        let mut shut = None;
        let mut event = None;
        for (index, candidate) in candidates[..*len].iter().enumerate() {
            let source = candidate.pending.as_ref().expect("discovered source");
            match source.condition(held, candidate.projection.as_ref())? {
                Some(WaitOutcome::SourceShut) => {
                    shut.get_or_insert((index, WaitOutcome::SourceShut));
                }
                Some(WaitOutcome::Event) => {
                    event.get_or_insert((index, WaitOutcome::Event));
                }
                None => {}
                _ => unreachable!("source level"),
            }
        }
        if let Some((index, outcome)) = shut.or(event) {
            return Ok(Err(Decision::from_source(index as u8, outcome)?.result()));
        }
        if let Some((sign, count)) = finite {
            if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
                return Ok(Err(Decision::TimedOut.result()));
            }
            set.check_deadline_index(held, sign)?;
            held.access(&sign.deadlines)
                .expect("Sign")
                .check_capacity()?;
        }
        let wait = arm_wait(
            held,
            set,
            current.room,
            original,
            &mut candidates[..*len],
            finite,
        )?;
        Ok::<_, Error>(Ok((wait, continuation)))
    })??;
    drop(preparation);

    match arm {
        Err(immediate) => Ok(immediate),
        Ok((wait, continuation)) => {
            // Only the matching native Leave can make this Park settleable.
            unsafe { running.local.leave(original, continuation) };
            Ok(current.resume_with(|units| units.take_wait_result(current.id(), wait))?)
        }
    }
}

fn check_arm(
    held: &mut TurnAccess<'_>,
    current: &Current,
    original: Occupancy,
    timed: bool,
) -> Result<&'static Continuation, Error> {
    let units = held.access(&current.units.state).expect("Unit");
    units.check_wait_result_slot(current.id())?;
    let (binding, continuation) = units.live(current.id())?;
    if current.fund_entry().is_some()
        || binding.class != Class::Ordinary
        || binding.affinity.paired()
        || (timed
            && !binding
                .affinity
                .fixed(ProcessorId::new(original.processor())))
    {
        return Err(Error::Unsupported);
    }
    held.access(&current.room.state)
        .expect("Room")
        .check_observation_arm(original)?;
    Ok(continuation)
}

fn arm_wait<const C: usize, const M: usize, const D: usize>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M>,
    room: &Room,
    original: Occupancy,
    candidates: &mut [Candidate],
    finite: Option<(&Sign<'_, D, Occupancy>, u64)>,
) -> Result<TockId, Error> {
    let state = held.access(&set.state).expect("Tock owner");
    let wait = state.tocks.arm(set.identity(), original)?;
    let tock_use = state.tocks.use_target(wait);
    let roster = &mut state.rosters[wait.slot()];
    assert_eq!(roster.len, 0);
    roster.cursor = 0;

    let prepare = reserve_members(held, wait, candidates, tock_use).and_then(|()| {
        held.access(&room.state)
            .expect("Room")
            .request_leave(original, LeaveDestination::Observe(wait))?;
        Ok(())
    });

    if let Err(error) = prepare {
        rollback_members(held, set, wait, original, candidates);
        return Err(error);
    }

    publish_members(held, set, wait, candidates);
    if let Some((sign, count)) = finite {
        let (state, deadlines) = held
            .access_pair(&set.state, &sign.deadlines)
            .expect("Tock and Sign");
        let registration = deadlines
            .arm_observation(original, count, wait)
            .expect("prepaid deadline");
        state
            .tocks
            .bind_deadline(
                wait,
                original,
                ObservationDeadline {
                    sign: sign.identity(),
                    registration,
                    count,
                },
            )
            .expect("original clock");
    }
    let state = held.access(&set.state).expect("Tock owner");
    state.rosters[wait.slot()].len = candidates.len();
    state
        .tocks
        .bind_members(wait, original, candidates.len() as u8);
    state.scope = Some(original.unit().scope());
    Ok(wait)
}

fn reserve_members(
    held: &mut TurnAccess<'_>,
    wait: TockId,
    candidates: &mut [Candidate],
    tock_use: UseTarget,
) -> Result<(), Error> {
    for index in 0..candidates.len() {
        let (earlier, rest) = candidates.split_at_mut(index);
        let candidate = &mut rest[0];
        let source = candidate.pending.as_ref().expect("discovered source");
        let member = Member {
            wait,
            index: index as u8,
        };
        candidate.prepared = Some(source.source().reserve(held, member)?);
        source.prepare_use(
            held,
            candidate.prepared.as_ref().expect("prepared source"),
            tock_use,
            earlier.iter().filter_map(|entry| entry.grant.as_ref()),
            &mut candidate.grant,
        )?;
    }
    crate::basis::pend::PreparedUse::check_group(
        held,
        candidates
            .iter()
            .filter_map(|candidate| candidate.grant.as_ref()),
    )?;
    Ok(())
}

// Commit each original source registration in reservation order within
// its branch. Only accepted registrations enter the resident roster.
fn publish_members<const C: usize, const M: usize>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M>,
    wait: TockId,
    candidates: &mut [Candidate],
) {
    for (index, candidate) in candidates.iter_mut().enumerate() {
        let link = candidate
            .prepared
            .take()
            .expect("preflighted source registration")
            .publish(
                held,
                Member {
                    wait,
                    index: index as u8,
                },
                candidate.grant.take(),
            );
        held.access(&set.state).expect("Tock owner").rosters[wait.slot()].links[index] = Some(link);
    }
}

fn rollback_members<const C: usize, const M: usize>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M>,
    wait: TockId,
    original: Occupancy,
    candidates: &mut [Candidate],
) {
    for (index, candidate) in candidates.iter_mut().enumerate() {
        if let Some(prepared) = candidate.prepared.take() {
            prepared.rollback(
                held,
                Member {
                    wait,
                    index: index as u8,
                },
            );
        }
        // The private registration has not published an edge.
        candidate.grant = None;
    }
    let state = held.access(&set.state).expect("Tock owner");
    state.tocks.unarm(wait, original).expect("private Tock");
}
