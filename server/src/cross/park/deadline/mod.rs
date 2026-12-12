//! Joint Unit, Room and Sign waits against the actual local clock.

mod funded;
pub use funded::service_funded_deadlines;

use core::num::NonZeroUsize;
use metal::processor::treaty::DispatchSet;
use {
    crate::basis::{
        room::{Class, LeaveDestination},
        unit::FundedWaitOutcome,
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{self, MeterExit, ProcessorId},
    },
};
use {
    crate::{
        basis::{
            room::{self, Occupancy, Room, RoomState},
            sign::{DeadlineId, Deadlines, ObservationDeadline, Sign, TockId},
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
    metal::interrupt::treaty::{Reminder, ReminderError, ReminderProgress},
};

use super::Error;
use crate::cross::continuation::{Current, check_dispatchers};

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
    check_dispatchers(room, dispatchers).map_err(|error| DeadlineError::Execution(error.into()))?;
    let processor = dispatchers
        .current_processor()
        .map_err(|error| DeadlineError::Execution(error.into()))?;
    if processor.get() != sign.clock.processor() {
        return Err(DeadlineError::Execution(Error::Timing));
    }

    let (next, due) =
        settle_deadlines(room, sign, budget.get().min(N)).map_err(DeadlineError::Execution)?;
    program_deadlines(sign, timer, next, due)
}

pub(in crate::cross) fn program_deadlines<T: Reminder + ?Sized, const N: usize>(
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

pub(in crate::cross) fn settle_deadlines<const N: usize>(
    room: &Room,
    sign: &Sign<'_, N, Occupancy>,
    budget: usize,
) -> Result<(Option<u64>, bool), Error> {
    with_room_sign(room, sign, |room, deadlines| {
        // The mixed service can visit every member of this same heap. Let
        // it own the Due cursor while any finite source observation is live;
        // alternating budget-one passes must never keep skipping each other.
        if deadlines.mixed() {
            return Ok((deadlines.earliest(), deadlines.due().is_some()));
        }
        let lower = sign.clock.sample().ok_or(Error::Timing)?.count();
        deadlines.discover_due(lower, budget);
        for _ in 0..budget {
            let Some((registration, occupancy, _)) = deadlines.due() else {
                break;
            };
            settle_pure(room, deadlines, occupancy, registration)?;
        }
        Ok((deadlines.earliest(), deadlines.due().is_some()))
    })
}

/// Visit pure deadlines and finite Tocks of the wait set bound to this local
/// comparator. The caller protects the wait set throughout the pass.
pub(super) fn settle_observed_deadlines<const N: usize>(
    held: &mut TurnAccess<'_>,
    room: &Room,
    sign: &Sign<'_, N, Occupancy>,
    budget: usize,
    mut expire: impl FnMut(
        &mut TurnAccess<'_>,
        TockId,
        Occupancy,
        ObservationDeadline,
        u64,
    ) -> Result<(), Error>,
) -> Result<(), Error> {
    let Some(sample) = sign.clock.sample() else {
        return Ok(());
    };
    let lower = sample.count();
    let quota = budget.min(N);
    held.access(&sign.deadlines)
        .expect("deadline owner")
        .discover_due(lower, quota);
    for _ in 0..quota {
        let (room, deadlines) = held
            .access_pair(&room.state, &sign.deadlines)
            .expect("Room and deadline owner");
        let Some((registration, original, count)) = deadlines.due() else {
            break;
        };
        if lower < count {
            deadlines
                .rotate_due(registration, original)
                .expect("original Due slot");
            continue;
        }
        if let Some(wait) = deadlines
            .observation(registration, original)
            .expect("original Due slot")
        {
            let deadline = ObservationDeadline {
                sign: sign.identity(),
                registration,
                count,
            };
            expire(held, wait, original, deadline, lower)?;
            held.access(&sign.deadlines)
                .expect("deadline owner")
                .retire_due(registration, original)
                .expect("expired original reservation");
        } else {
            settle_pure(room, deadlines, original, registration)?;
        }
    }
    Ok(())
}

fn settle_pure<const N: usize>(
    room: &mut RoomState,
    deadlines: &mut Deadlines<Occupancy, N>,
    occupancy: Occupancy,
    registration: DeadlineId,
) -> Result<(), Error> {
    match room.settle_timeout(occupancy, registration) {
        Ok(()) => deadlines
            .retire_due(registration, occupancy)
            .expect("observed exact Due"),
        Err(room::Error::Busy) => deadlines
            .rotate_due(registration, occupancy)
            .expect("observed exact Due"),
        Err(error) => return Err(error.into()),
    }
    Ok(())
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

pub(in crate::cross::park) fn wait_until<const N: usize>(
    current: &Current,
    sign: &Sign<'_, N, Occupancy>,
    deadline: Deadline<'_>,
) -> Result<(), Error> {
    let running = current.running()?;
    let occupancy = running.occupancy;
    let local = running.local;
    let processor = ProcessorId::new(occupancy.processor());
    let funded = current.fund_entry();
    if !treaty::can_switch() || (funded.is_none() && !treaty::cooperative_ready()) {
        return Err(Error::Protection);
    }
    if processor.get() != sign.clock.processor() {
        return Err(Error::Timing);
    }
    let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
    if count == u64::MAX {
        return Err(Error::Timing);
    }
    if let Some(fund) = funded {
        if !treaty::stop_ready_in(running.native)
            || local.accounting().observed() != Ok(Some(occupancy))
        {
            return Err(Error::Protection);
        }
        let qualification = local.accounting().qualification().ok_or(Error::Gone)?;
        if qualification.native != running.native {
            return Err(Error::Protection);
        }
        if fund.sign != sign.identity()
            || count >= fund.closes
            || !core::ptr::eq(sign.clock, qualification.timing.clock())
        {
            return Err(Error::Timing);
        }
        drop(qualification);
        if running.native.is_some() || current.has_multiple_dispatchers() {
            if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
                return Ok(());
            }
            if !occupancy.has_successor() {
                return Err(Error::IdentityExhausted);
            }
            let context = local
                .record_metered_exit(occupancy, MeterExit::Deadline(count))
                .ok_or(Error::Gone)?;
            // Keep rooted and shared wait registration off the masked,
            // metered Unit stack. The original dispatcher arms it after
            // the actual departure, with the same Meter and Charge.
            unsafe { local.leave(occupancy, context) };
            let outcome = fund.wait_reply.take();
            current.admit_resumed()?;
            // A refused Sign admission returns to Ready, retaining the actual
            // failure. The original dispatcher settles its Meter before resume.
            return match outcome {
                Some(FundedWaitOutcome::Accepted) => Ok(()),
                Some(FundedWaitOutcome::Capacity) => Err(Error::Capacity),
                Some(FundedWaitOutcome::IdentityExhausted) => Err(Error::IdentityExhausted),
                None => Err(Error::State),
            };
        }
    }
    let units = current.units;
    let room = current.room;
    let mut workspace = TurnWorkspace::<3>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&sign.deadlines).expect("Sign owner");
    let context = plan.acquire(TurnMode::Slow, |held| {
        let units = held.access(&units.state).expect("Unit protection");
        let (binding, context) = units.live(current.id())?;
        if !binding.affinity.fixed(processor) {
            return Err(Error::Unsupported);
        }
        let class = binding.class;
        let (room, deadlines) = held
            .access_pair(&room.state, &sign.deadlines)
            .expect("Room and Sign protection");
        match (class, current.fund_entry().map(|entry| entry.id)) {
            (Class::Ordinary, None) => room.check_unfunded(occupancy)?,
            (Class::Funded(id), Some(expected)) if id == expected => {
                room.check_funded(id, occupancy)?;
                let fund = room.fund(processor, id)?;
                if fund.sign != sign.identity() || count >= fund.schedule.closes() {
                    return Err(Error::Timing);
                }
            }
            _ => return Err(Error::Gone),
        }
        if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
            return Ok(None);
        }
        let registration = deadlines.arm(occupancy, count)?;
        if let Err(error) = room.request_leave(occupancy, LeaveDestination::Wait(registration)) {
            deadlines
                .unarm(registration, occupancy)
                .expect("just armed Tock");
            return Err(error.into());
        }
        Ok(Some(context))
    })??;
    if let Some(context) = context {
        // Resume only after the original receipt and timeout have settled.
        unsafe { local.leave(occupancy, context) };
        current.admit_resumed()?;
    }
    Ok(())
}

impl Current {
    /// Wait for a deadline in this fixed processor's Sign clock domain.
    /// Success follows a trustworthy local sample reaching the original target.
    ///
    /// # Safety
    /// The resident dispatcher retains this exact Sign and its original
    /// comparator. It must be able to service every accepted wait, even
    /// while this Unit is off the processor, and keep a valid native wake path.
    /// In the single-dispatcher funded profile the admitted stop bounds cover
    /// the masked Arm, including all Turn acquisition, release and failure
    /// paths. Exclude competing access during that prefix. In a rooted or
    /// shared scope the bounds cover the Meter handoff and actual departure.
    /// Use the original Sign with `vacate_funded_with_sign` after departure.
    pub unsafe fn wait_until<const N: usize>(
        &mut self,
        sign: &Sign<'_, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        wait_until(self, sign, deadline)
    }
}
