//! Joint Unit, Room and Sign waits against the actual local clock.

use crate::{
    basis::{
        room::{self, LeaveDestination, Occupancy, Room, RoomState},
        sign::{Deadlines, Sign},
        unit::UnitId,
    },
    metal::{
        chrono::treaty::Deadline,
        interrupt::treaty::{Reminder, ReminderError, ReminderProgress},
        processor::treaty::{self, DispatchSet, Dispatcher},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::num::NonZeroUsize;

use super::{Error, UnitPool, dispatch::dispatcher, local};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeadlineProgress {
    Idle,
    Armed,
    /// The original receiver must accept the expired comparator's interrupt.
    AwaitInterrupt,
    Recheck,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeadlineError<T> {
    Execution(Error),
    Timer(T),
}

/// Progress local pure-deadline waits and adjust their dedicated comparator.
///
/// The dispatcher owns this timer for Sign and must arrange a native wake
/// path while armed. Retry Recheck and retained timer effects before
/// sleeping. AwaitInterrupt leaves the original comparator asserted
/// for its native receiver, which must accept and finish that claim
/// before the next comparison can be committed.
///
/// # Safety
/// The supplied comparator is dedicated to this Sign, is in the same
/// local clock domain, and has no stop or wake obligations outside it.
/// Reuse its original receiver through any unsettled native effects.
/// Keep its interrupt handler from borrowing the comparator during this
/// ordinary exclusive access.
pub unsafe fn service_deadlines<T: Reminder, const N: usize>(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    sign: &Sign<'_, N, Occupancy>,
    timer: &mut T,
    budget: NonZeroUsize,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    let (processor, _) = dispatcher(room, dispatchers).map_err(DeadlineError::Execution)?;
    if processor.get() != sign.clock.processor() {
        return Err(DeadlineError::Execution(Error::Timing));
    }

    let (next, due) =
        settle_deadlines(room, sign, budget.get().min(N)).map_err(DeadlineError::Execution)?;
    program_deadlines(sign, timer, next, due)
}

pub(super) fn program_deadlines<T: Reminder + ?Sized, const N: usize>(
    sign: &Sign<'_, N, Occupancy>,
    timer: &mut T,
    next: Option<u64>,
    due: bool,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    // A remaining Due entry requires ordinary progress before a new
    // request. A live physical expiry still owns its actual reception.
    let next = if due {
        None
    } else {
        next.map(|count| sign.clock.deadline(count))
    };
    let progress = timer
        .recheck(sign.clock, next)
        .map_err(|error| match error {
            ReminderError::Timing => DeadlineError::Execution(Error::Timing),
            ReminderError::Timer(error) => DeadlineError::Timer(error),
        })?;
    Ok(match progress {
        ReminderProgress::AwaitInterrupt => DeadlineProgress::AwaitInterrupt,
        ReminderProgress::Recheck => DeadlineProgress::Recheck,
        _ if due => DeadlineProgress::Recheck,
        ReminderProgress::Idle => DeadlineProgress::Idle,
        ReminderProgress::Armed => DeadlineProgress::Armed,
    })
}

pub(super) fn settle_deadlines<const N: usize>(
    room: &Room,
    sign: &Sign<'_, N, Occupancy>,
    budget: usize,
) -> Result<(Option<u64>, bool), Error> {
    with_room_sign(room, sign, |room, deadlines| {
        let lower = sign.clock.sample().ok_or(Error::Timing)?.count();
        deadlines.discover_due(lower, budget);
        for _ in 0..budget {
            let Some((tock, occupancy, _)) = deadlines.due() else {
                break;
            };
            match room.settle_timeout(occupancy, tock) {
                Ok(()) => deadlines
                    .retire_due(tock, occupancy)
                    .expect("observed exact Due"),
                Err(room::Error::Busy) => deadlines
                    .rotate_due(tock, occupancy)
                    .expect("observed exact Due"),
                Err(error) => return Err(error.into()),
            }
        }
        Ok((deadlines.earliest(), deadlines.due().is_some()))
    })
}

fn with_room_sign<const N: usize, R>(
    room: &Room,
    sign: &Sign<'_, N, Occupancy>,
    operation: impl FnOnce(&mut RoomState, &mut Deadlines<Occupancy, N>) -> Result<R, Error>,
) -> Result<R, Error> {
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&sign.deadlines).expect("Sign owner");
    plan.acquire(TurnMode::Slow, |held| {
        let (room, deadlines) = held
            .access_pair(&room.state, &sign.deadlines)
            .expect("complete Room and Sign plan");
        operation(room, deadlines)
    })?
}

pub(super) fn wait_until<const N: usize>(
    units: &UnitPool,
    room: &Room,
    records: &'static [Dispatcher<Occupancy>],
    unit: UnitId,
    sign: &Sign<'_, N, Occupancy>,
    deadline: Deadline<'_>,
) -> Result<(), Error> {
    let (processor, local) = local(records)?;
    if !treaty::cooperative_ready() || !treaty::can_switch() {
        return Err(Error::Protection);
    }
    if processor.get() != sign.clock.processor() {
        return Err(Error::Timing);
    }
    let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
    if count == u64::MAX {
        return Err(Error::Timing);
    }
    let occupancy = local
        .running()
        .filter(|active| active.unit() == unit)
        .ok_or(Error::Gone)?;
    let mut workspace = TurnWorkspace::<3>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&sign.deadlines).expect("Sign owner");
    let context = plan.acquire(TurnMode::Slow, |held| {
        let units = held.access(&units.state).expect("Unit protection");
        let (binding, context) = units.live(unit)?;
        if binding.affinity != Some(processor) {
            return Err(Error::Unsupported);
        }
        let (room, deadlines) = held
            .access_pair(&room.state, &sign.deadlines)
            .expect("Room and Sign protection");
        room.check_occupied(occupancy)?;
        if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
            return Ok(None);
        }
        let tock = deadlines
            .arm(occupancy, count)
            .map_err(|_| Error::Capacity)?;
        if let Err(error) = room.request_leave(occupancy, LeaveDestination::Wait(tock)) {
            deadlines.unarm(tock, occupancy).expect("just armed Tock");
            return Err(error.into());
        }
        Ok(Some(context))
    })??;
    if let Some(context) = context {
        // Resume only after the original receipt and timeout have settled.
        unsafe { local.leave(occupancy, context) };
    }
    Ok(())
}
