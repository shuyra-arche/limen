//! Direct Copy observations under the original Queue, Pend and Room Turns.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        copy::{CopyWaits, Permit, Queue, QueueId, Rights},
        pend::{self, MAX_DEPTH},
        room::{AdmissionId, LeaveDestination, Occupancy, Room},
        sign::{ObservationDeadline, Sign, WaitOutcome},
        unit::{End, UnitId},
    },
    cross::{HoldingSource, holding::CAGE_HOLDING_TURNS},
    metal::{
        chrono::treaty::Deadline,
        interrupt::treaty::Reminder,
        processor::treaty::DispatchSet,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use super::{
    Current, DeadlineError, DeadlineProgress, Error, UnitPool, check_dispatchers,
    observed::{check_arm, deliver_result},
    wait::{program_deadlines, settle_observed_deadlines},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyWaitProgress {
    pub settled: usize,
    pub recheck: bool,
}

struct Source<const Q: usize, const W: usize> {
    queue: &'static Queue<Q>,
    id: QueueId,
    waits: &'static CopyWaits<W, Occupancy>,
}

impl<const Q: usize, const W: usize> Source<Q, W> {
    fn condition(&self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error> {
        Ok(self.queue.observation(held, self.id, self.waits.owner())?)
    }

    fn plan<'a, const D: usize>(
        &self,
        plan: &mut TurnPlan<'a, '_>,
        units: &'a UnitPool,
        room: &'a Room,
        sign: Option<&'a Sign<'_, D, Occupancy>>,
    ) {
        plan.insert(&units.state).expect("Unit owner");
        plan.insert(&room.state).expect("Room owner");
        self.queue.plan_observation(plan);
        plan.insert(&self.waits.tocks)
            .expect("Copy observation owner");
        if let Some(sign) = sign {
            plan.insert(&sign.deadlines).expect("deadline owner");
        }
    }

    fn with_index<const D: usize, R>(
        &self,
        units: &UnitPool,
        room: &Room,
        sign: Option<&Sign<'_, D, Occupancy>>,
        operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        room.check_scope(units.scope)?;
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        self.plan(&mut plan, units, room, sign);
        plan.acquire(TurnMode::Slow, operation)?
    }
}

impl Current {
    /// Observe this exact Copy head through a live PULL holding. A ready result
    /// authorizes a recheck and a later Claim through the normal queue path.
    /// Service the original Queue and its observation supply after a source,
    /// grant or native departure change. Arm needs four local Turn nodes
    /// plus the distinct nodes of the supplied holding.
    pub fn wait_copy<'a, const Q: usize, const W: usize>(
        &self,
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        permit: impl Into<HoldingSource<'a, Permit>>,
    ) -> Result<WaitOutcome, Error> {
        wait::<Q, W, 0>(self, Source { queue, id, waits }, None, permit)
    }

    /// Wait for the same Copy condition or a deadline in the original clock.
    ///
    /// # Safety
    /// A resident service must drive the original Copy, its dedicated clock
    /// and comparator, and the original machine departure through settlement.
    /// Allow five local Turn nodes plus the distinct nodes of the holding.
    pub unsafe fn wait_copy_until<'a, const Q: usize, const W: usize, const D: usize>(
        &self,
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        sign: &'static Sign<'static, D, Occupancy>,
        deadline: Deadline<'_>,
        permit: impl Into<HoldingSource<'a, Permit>>,
    ) -> Result<WaitOutcome, Error> {
        wait(
            self,
            Source { queue, id, waits },
            Some((sign, deadline)),
            permit,
        )
    }
}

fn wait<'a, const Q: usize, const W: usize, const D: usize>(
    current: &Current,
    source: Source<Q, W>,
    deadline: Option<(&'static Sign<'static, D, Occupancy>, Deadline<'_>)>,
    permit: impl Into<HoldingSource<'a, Permit>>,
) -> Result<WaitOutcome, Error> {
    let running = current.running()?;
    let original = running.occupancy;
    let finite = deadline
        .map(|(sign, deadline)| {
            let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
            if count == u64::MAX || original.processor() != sign.clock.processor() {
                return Err(Error::Timing);
            }
            Ok((sign, count))
        })
        .transpose()?;
    let authority = permit.into().discover()?;
    let identity = source.waits.source(source.id);
    let mut work = TurnWorkspace::<{ 5 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = work.plan();
    source.plan(
        &mut plan,
        current.units,
        current.room,
        finite.map(|(sign, _)| sign),
    );
    authority.plan(&mut plan)?;
    let arm = plan.acquire(TurnMode::Slow, |held| {
        let grant = authority.holding(held)?;
        grant.resolve(held)?.check(source.id, Rights::PULL)?;
        let continuation = check_arm(held, current, original, finite.is_some())?;
        if let Some(ready) = source.condition(held)? {
            return Ok(Err(ready));
        }
        if let Some((sign, count)) = finite {
            if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
                return Ok(Err(WaitOutcome::TimedOut));
            }
            let (tocks, deadlines) = held
                .access_pair(&source.waits.tocks, &sign.deadlines)
                .expect("observation and deadline owner");
            if !deadlines.accepts_source(identity)
                || tocks
                    .clock()
                    .is_some_and(|original| original != sign.identity())
            {
                return Err(Error::Busy);
            }
            if !deadlines.has_capacity() {
                return Err(Error::Capacity);
            }
        }
        let tocks = held.access(&source.waits.tocks).expect("observation owner");
        let wait = tocks.arm(identity, original)?;
        let effect = tocks.use_target(wait);
        let prepare = (|| {
            let prepared = grant.prepare_use(held, effect)?;
            held.access(&current.room.state)
                .expect("Room")
                .request_leave(original, LeaveDestination::Observe(wait))?;
            Ok::<_, Error>(prepared)
        })();
        let prepared = match prepare {
            Ok(prepared) => prepared,
            Err(error) => {
                held.access(&source.waits.tocks)
                    .expect("observation owner")
                    .unarm(wait, original)
                    .expect("private Arm");
                return Err(error);
            }
        };
        let registration = prepared.publish(held);
        held.access(&source.waits.tocks)
            .expect("observation owner")
            .bind_grant(wait, original, registration);
        if let Some((sign, count)) = finite {
            let (tocks, deadlines) = held
                .access_pair(&source.waits.tocks, &sign.deadlines)
                .expect("observation and deadline owner");
            let registration = deadlines
                .arm_observation(original, count, wait)
                .expect("prepaid deadline");
            tocks
                .bind_deadline(
                    wait,
                    original,
                    ObservationDeadline {
                        sign: sign.identity(),
                        registration,
                        count,
                    },
                )
                .expect("original local clock");
        }
        source
            .queue
            .retain_observation(held, source.id, source.waits.owner());
        Ok(Ok((wait, continuation)))
    })??;
    match arm {
        Err(result) => Ok(result),
        Ok((wait, continuation)) => {
            // The Room can deliver the winner only after this native Leave.
            unsafe { running.local.leave(original, continuation) };
            current.resume_with(|units| units.take_observed_result(current.unit, wait))
        }
    }
}

/// Budgeted progress for untimed Copy observations and pending native Leaves.
///
/// Drive this service after a queue change, a branch cancellation or a pending
/// native Vacate, using a wake or periodic progress on its resident dispatcher.
pub fn service_copy<const Q: usize, const W: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    queue: &'static Queue<Q>,
    id: QueueId,
    waits: &'static CopyWaits<W, Occupancy>,
    budget: NonZeroUsize,
) -> Result<CopyWaitProgress, Error> {
    check_dispatchers(room, dispatchers)?;
    dispatchers.resident_dispatcher()?;
    settle::<Q, W, 0>(
        units,
        room,
        &Source { queue, id, waits },
        None,
        budget.get(),
    )
}

/// Progress Copy and ordinary deadlines against their local comparator.
///
/// # Safety
/// The timer owns this Sign's exclusive comparator and its native receiver.
/// Finish an asserted interrupt through the original receiver before rearming.
/// Keep the original dispatcher resident and arrange queue, grant and Vacate
/// wakes or periodic service independently of timer interrupts.
pub unsafe fn service_copy_deadlines<
    T: Reminder,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    queue: &'static Queue<Q>,
    id: QueueId,
    waits: &'static CopyWaits<W, Occupancy>,
    sign: &Sign<'_, D, Occupancy>,
    timer: &mut T,
    budget: NonZeroUsize,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    check_dispatchers(room, dispatchers).map_err(DeadlineError::Execution)?;
    let (processor, _) = dispatchers
        .resident_dispatcher()
        .map_err(|error| DeadlineError::Execution(error.into()))?;
    if processor.get() != sign.clock.processor() {
        return Err(DeadlineError::Execution(Error::Timing));
    }
    let source = Source { queue, id, waits };
    source
        .with_index(units, room, Some(sign), |held| {
            check_index(held, &source, sign)?;
            settle_observed_deadlines(
                held,
                room,
                sign,
                budget.get(),
                |held, wait, original, deadline, lower| {
                    let tocks = held.access(&waits.tocks).expect("observation owner");
                    tocks.expire(wait, original, deadline, lower)?;
                    tocks
                        .clear_deadline(wait, original, deadline)
                        .expect("expired original registration");
                    Ok(())
                },
            )
        })
        .map_err(DeadlineError::Execution)?;

    let progress =
        settle(units, room, &source, Some(sign), budget.get()).map_err(DeadlineError::Execution)?;
    let (next, due) = source
        .with_index(units, room, Some(sign), |held| {
            check_index(held, &source, sign)?;
            let deadlines = held.access(&sign.deadlines).expect("deadline owner");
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

fn check_index<const Q: usize, const W: usize, const D: usize>(
    held: &mut TurnAccess<'_>,
    source: &Source<Q, W>,
    sign: &Sign<'_, D, Occupancy>,
) -> Result<(), Error> {
    let (tocks, deadlines) = held
        .access_pair(&source.waits.tocks, &sign.deadlines)
        .expect("Copy observation and deadline owner");
    let expected = source.waits.source(source.id);
    if tocks
        .source_id()
        .is_some_and(|original| original != expected)
        || tocks
            .clock()
            .is_some_and(|original| original != sign.identity())
        || !deadlines.accepts_source(expected)
    {
        return Err(Error::Gone);
    }
    Ok(())
}

fn settle<const Q: usize, const W: usize, const D: usize>(
    units: &UnitPool,
    room: &Room,
    source: &Source<Q, W>,
    sign: Option<&Sign<'_, D, Occupancy>>,
    budget: usize,
) -> Result<CopyWaitProgress, Error> {
    room.check_scope(units.scope)?;
    let expected = source.waits.source(source.id);
    let mut settled = 0;
    for _ in 0..budget.min(W) {
        let candidate = source.waits.tocks.acquire(|tocks| {
            if tocks.source_id() != Some(expected)
                || tocks
                    .clock()
                    .is_some_and(|clock| sign.is_none_or(|sign| sign.identity() != clock))
            {
                return None;
            }
            // Every Copy observation has a retained grant. Visit it even if
            // there was no source hint, to recover revocation and lost wakes.
            tocks.candidate(false)
        })?;
        let Some((wait, original, Some(grant))) = candidate else {
            continue;
        };
        let mut work = TurnWorkspace::<{ 5 + MAX_DEPTH }>::new();
        let mut plan = work.plan();
        source.plan(&mut plan, units, room, sign);
        if let Err(error) = grant.plan_admission(&mut plan) {
            if source
                .waits
                .tocks
                .acquire(|tocks| tocks.grant(wait, original))
                .is_ok_and(|r| r.is_err())
            {
                continue;
            }
            return Err(error.into());
        }
        let delivered = plan.acquire(TurnMode::Slow, |held| {
            let tocks = held.access(&source.waits.tocks).expect("observation owner");
            if tocks.grant(wait, original) != Ok(Some(grant))
                || tocks
                    .clock()
                    .is_some_and(|clock| sign.is_none_or(|sign| sign.identity() != clock))
            {
                return Ok(false);
            }
            let clock = tocks.service_clock(wait, original)?;
            let deadline = tocks.deadline(wait, original)?;
            let ready = match grant.check_admission(held) {
                Ok(()) => source.condition(held)?,
                Err(pend::Error::Revoked) => {
                    held.access(&source.waits.tocks)
                        .expect("observation owner")
                        .cancel(wait, original)?;
                    None
                }
                Err(error) => return Err(error.into()),
            };
            let Some(outcome) = held
                .access(&source.waits.tocks)
                .expect("observation owner")
                .resolve_source(wait, original, ready)?
            else {
                return Ok(false);
            };
            if let Some(deadline) = deadline {
                let sign = sign.expect("original timed service");
                let (tocks, deadlines) = held
                    .access_pair(&source.waits.tocks, &sign.deadlines)
                    .expect("observation and deadline owner");
                if deadlines.observation(deadline.registration, original) != Ok(Some(wait)) {
                    return Err(Error::Gone);
                }
                deadlines
                    .withdraw(deadline.registration, original)
                    .expect("original deadline");
                tocks
                    .clear_deadline(wait, original, deadline)
                    .expect("resolved original Tock");
            }
            if !deliver_result(held, units, room, wait, original, outcome, Some(grant))? {
                return Ok(false);
            }
            held.access(&source.waits.tocks)
                .expect("observation owner")
                .retire(wait, original)
                .expect("settled original observation");
            source
                .queue
                .release_observation(held, source.id, source.waits.owner());
            if clock.is_some() {
                held.access(&sign.expect("original clock").deadlines)
                    .expect("deadline owner")
                    .finish_observation(wait);
            }
            Ok(true)
        })??;
        settled += usize::from(delivered);
    }

    let recheck = source.with_index(units, room, sign, |held| {
        let tocks = held.access(&source.waits.tocks).expect("observation owner");
        if tocks.source_id() != Some(expected) {
            return Ok(false);
        }
        let ready = source.condition(held)?.is_some();
        Ok(held
            .access(&source.waits.tocks)
            .expect("observation owner")
            .needs_service(ready))
    })?;
    Ok(CopyWaitProgress { settled, recheck })
}

/// Withdraw the exact parked admission and retain its first result for a
/// later trusted submission. The service still owns settlement.
pub fn withdraw_copy_wait<const Q: usize, const W: usize>(
    units: &UnitPool,
    room: &Room,
    queue: &'static Queue<Q>,
    id: QueueId,
    waits: &'static CopyWaits<W, Occupancy>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    cancel(
        units,
        room,
        Source { queue, id, waits },
        unit,
        admission,
        false,
    )
}

/// Stop the exact parked Unit through its original queue and observation.
///
/// # Safety
/// A trusted caller owns STOP and may abandon this suspended continuation.
/// Keep the original dispatcher and Copy observer service until settlement.
pub unsafe fn stop_copy_wait<const Q: usize, const W: usize>(
    units: &UnitPool,
    room: &Room,
    queue: &'static Queue<Q>,
    id: QueueId,
    waits: &'static CopyWaits<W, Occupancy>,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    cancel(
        units,
        room,
        Source { queue, id, waits },
        unit,
        admission,
        true,
    )
}

fn cancel<const Q: usize, const W: usize>(
    units: &UnitPool,
    room: &Room,
    source: Source<Q, W>,
    unit: UnitId,
    admission: AdmissionId,
    stop: bool,
) -> Result<(), Error> {
    source.with_index::<0, _>(units, room, None, |held| {
        let (original, wait) = held
            .access(&room.state)
            .expect("Room")
            .observation_wait(unit, admission)?;
        if wait.source() != source.waits.source(source.id) {
            return Err(Error::Gone);
        }
        held.access(&source.waits.tocks)
            .expect("observation owner")
            .check_wait(wait, original)?;
        let units = held.access(&units.state).expect("Unit");
        if stop {
            units.begin_end(unit, End::Cancelled)?;
        } else {
            units.live(unit)?;
        }
        held.access(&source.waits.tocks)
            .expect("observation owner")
            .cancel(wait, original)
            .expect("preflighted observation");
        held.access(&room.state)
            .expect("Room")
            .withdraw_observation(original, wait)
            .expect("preflighted admission");
        Ok(())
    })
}
