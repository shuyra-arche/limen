//! Service the shared deadline heap, its comparator and one local Tick.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        room::{Occupancy, Room},
        sign::{Sign, Tick, TickDeadline},
    },
    metal::{interrupt::treaty::Reminder, processor::treaty::DispatchSet},
};

use super::{
    DeadlineError, DeadlineProgress, Error, UnitPool, check_dispatchers,
    tick::{settle_observations, with_tick_index},
    wait::{program_deadlines, settle_pure},
};

/// Progress pure deadline waits and finite or untimed observations of this Tick.
/// Each pass budgets deadline discovery, Due attempts, grant-index collection
/// and Tick delivery separately. An expired comparator keeps its actual interrupt responsibility.
///
/// # Safety
/// The comparator must satisfy the dedicated-clock and receiver obligations of
/// `service_deadlines`. While this Sign carries finite Tick waits, service its
/// original Tick on the clock's own Executor using this mixed operation. Keep
/// that Executor and four Turn nodes resident, plus the full ancestry of any
/// registered LISTEN branch. Provide independent
/// wakes or periodic service for comparator, Tick and native departure work.
/// Callers must continue through Recheck and outstanding interrupt effects.
pub unsafe fn service_tick_deadlines<T: Reminder, const N: usize, const D: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    tick: &Tick<N, Occupancy>,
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

    with_tick_index(units, room, tick, Some(sign), |held| {
        let (observations, deadlines) = held
            .access_pair(&tick.state, &sign.deadlines)
            .expect("Tick and clock");
        if observations
            .clock()
            .is_some_and(|clock| clock != sign.identity())
            || !deadlines.accepts_tick(observations.identity())
        {
            return Err(Error::Gone);
        }
        let sample = sign.clock.sample();
        if let Some(sample) = sample {
            let lower = sample.count();
            let quota = budget.get().min(D);
            deadlines.discover_due(lower, quota);
            for _ in 0..quota {
                let (room, deadlines) = held
                    .access_pair(&room.state, &sign.deadlines)
                    .expect("Room and clock");
                let Some((registration, original, count)) = deadlines.due() else {
                    break;
                };
                if lower < count {
                    // Keep the original Due discoverable if this sample cannot
                    // confirm the deadline at the final Resolve.
                    deadlines
                        .rotate_due(registration, original)
                        .expect("observed Due");
                    continue;
                }
                if let Some(wait) = deadlines
                    .tick(registration, original)
                    .expect("observed Due")
                {
                    let (observations, deadlines) = held
                        .access_pair(&tick.state, &sign.deadlines)
                        .expect("Tick and clock");
                    // An accepted Tock's exact clock can prove timeout even
                    // if its LISTEN holding has since moved or been revoked.
                    // A previously selected source or cancellation still wins.
                    let deadline = TickDeadline {
                        sign: sign.identity(),
                        registration,
                        count,
                    };
                    observations.expire(wait, original, deadline, lower)?;
                    deadlines
                        .retire_due(registration, original)
                        .expect("original Due");
                    observations
                        .clear_deadline(wait, original, deadline)
                        .expect("original resolved Tock");
                } else {
                    settle_pure(room, deadlines, original, registration)?;
                }
            }
        }
        Ok(())
    })
    .map_err(DeadlineError::Execution)?;

    // A failed counter sample postpones expiry only. Each registered listener
    // rechecks its own branch, independent of other Due and source candidates.
    settle_observations(units, room, tick, Some(sign), budget.get())
        .map_err(DeadlineError::Execution)?;
    let (next, due, observations) = with_tick_index(units, room, tick, Some(sign), |held| {
        let (current, deadlines) = held
            .access_pair(&tick.state, &sign.deadlines)
            .expect("Tick and clock");
        if current
            .clock()
            .is_some_and(|clock| clock != sign.identity())
            || !deadlines.accepts_tick(current.identity())
        {
            return Err(Error::Gone);
        }
        let next = deadlines.earliest();
        Ok((
            next,
            deadlines.due().is_some(),
            current.needs_service() || (next.is_some() && sign.clock.sample().is_none()),
        ))
    })
    .map_err(DeadlineError::Execution)?;

    let progress = program_deadlines(sign, timer, next, due)?;
    Ok(match progress {
        DeadlineProgress::Idle | DeadlineProgress::Armed if observations => {
            DeadlineProgress::Recheck
        }
        other => other,
    })
}
