//! One ordinary dispatcher pass over its Room and its local reminder.

use core::num::NonZeroUsize;

use crate::{
    basis::{
        room::{IdleObservation, Occupancy, Room},
        sign::Sign,
    },
    metal::{
        chrono::treaty::Deadline, interrupt::treaty::Reminder, processor::treaty::DispatchSet,
    },
};

use super::{DeadlineError, DeadlineProgress, Error, WaitSet, retirement::settle_wait_deadlines};
use crate::cross::continuation::UnitPool;

pub enum Schedule<'clock> {
    /// Call ordinary enter after releasing the comparator borrow. The nominee
    /// can change before Occupy, so an empty dispatch takes another pass.
    Dispatch {
        /// Earliest future wait observed for this dispatch. Retain it for a
        /// declined tick while this Unit owns the processor; Sign decides it.
        next_wait: Option<Deadline<'clock>>,
    },
    /// Maintain the native wake route and recheck the observation at the
    /// platform's idle boundary. A timer or a Ready publication wakes it.
    Idle(IdleObservation),
    /// Bounded work remains, or the requested comparison was already reached.
    Recheck,
    /// Receive the original physical expiry before programming another target.
    AwaitInterrupt,
}

/// Service the original waits before choosing the next ordinary action.
/// The scheduling owner supplies a deadline for this dispatch in Sign's
/// clock. Ignore it while idle. While Ready, arm the earlier of this target
/// and Sign's next wake on their single comparator. An accepted IRQ can
/// request_preempt a registered span; only a later ordinary pass can decide
/// a Tock's deadline from the original reference clock.
///
/// # Safety
/// Dedicate this comparator and its original receiver to this local
/// scheduler and Sign. End the exclusive borrow before dispatch or native
/// interrupt reception. Preserve the wake route, including outstanding
/// native effects and a new scheduling opportunity after a declined tick.
pub unsafe fn schedule<'clock, R: Reminder, const C: usize, const M: usize, const D: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    set: &WaitSet<C, M>,
    sign: &Sign<'clock, D, Occupancy>,
    timer: &mut R,
    deadline: Deadline<'_>,
    budget: NonZeroUsize,
) -> Result<Schedule<'clock>, DeadlineError<R::Failure>> {
    let count = sign
        .clock
        .count_for(deadline)
        .ok_or(DeadlineError::Execution(Error::Timing))?;
    let work = settle_wait_deadlines(units, room, dispatchers, set, sign, budget)
        .map_err(DeadlineError::Execution)?;
    let idle = room
        .observe_idle(dispatchers)
        .map_err(|err| DeadlineError::Execution(err.into()))?;
    let dispatch = idle.is_none().then_some(count);
    let next_wait = work.next.map(|next| sign.clock.deadline(next));
    Ok(match work.program(sign, timer, dispatch)? {
        DeadlineProgress::Recheck => Schedule::Recheck,
        DeadlineProgress::AwaitInterrupt => Schedule::AwaitInterrupt,
        DeadlineProgress::Idle | DeadlineProgress::Armed => match idle {
            Some(observation) => Schedule::Idle(observation),
            None => Schedule::Dispatch { next_wait },
        },
    })
}
