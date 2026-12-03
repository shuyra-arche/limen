//! Service the shared deadline heap, its comparator and one local Tick.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        room::{Occupancy, Room},
        sign::{ObservationOwner, Sign, Tick},
    },
    metal::{interrupt::treaty::Reminder, processor::treaty::DispatchSet},
};

use super::{
    DeadlineError, DeadlineProgress, Error, UnitPool, check_dispatchers,
    tick::{settle_observations, with_tick_index},
    wait::{program_deadlines, settle_observed_deadlines},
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
            .tocks
            .clock()
            .is_some_and(|clock| clock != sign.identity())
            || !deadlines.accepts_owner(ObservationOwner::Tick(observations.identity()))
        {
            return Err(Error::Gone);
        }
        settle_observed_deadlines(
            held,
            room,
            sign,
            budget.get(),
            |held, wait, original, deadline, lower| {
                let observations = held.access(&tick.state).expect("Tick");
                observations.tocks.expire(wait, original, deadline, lower)?;
                observations
                    .tocks
                    .clear_deadline(wait, original, deadline)
                    .expect("original resolved Tock");
                Ok(())
            },
        )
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
            .tocks
            .clock()
            .is_some_and(|clock| clock != sign.identity())
            || !deadlines.accepts_owner(ObservationOwner::Tick(current.identity()))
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
