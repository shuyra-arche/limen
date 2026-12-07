//! Service the original Sign comparator outside a live Charge.
use crate::{
    basis::{
        room::{FundId, Occupancy, Room},
        sign::Sign,
    },
    cross::{
        continuation::check_funded_local as check_local,
        execution::{
            DeadlineProgress,
            wait::{program_deadlines, settle_deadlines},
        },
        occupancy::{
            charge::{FundError, Reason as Error},
            entry::dispatcher,
        },
    },
    metal::{interrupt::treaty::ReminderProgress, processor::treaty::DispatchSet},
};
use core::{num::NonZeroUsize, ptr};

/// Recheck the bound Sign on the original comparator, without a live
/// Charge. An expired setting is left for its actual native receiver.
pub fn service_funded_deadlines<const N: usize>(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
    budget: NonZeroUsize,
) -> Result<DeadlineProgress, FundError> {
    let (processor, local) = dispatcher(room, dispatchers)?;
    check_local().map_err(Error::from)?;
    let qualification = local.accounting().qualification().ok_or(Error::State)?;
    let original = room
        .state
        .acquire(|room| room.fund(processor, fund).map(|fund| fund.sign))
        .map_err(Error::from)?
        .map_err(Error::from)?;
    if original != sign.identity() || !ptr::eq(sign.clock, qualification.timing.clock()) {
        return Err(Error::Timing.into());
    }
    if !local.accounting().idle() {
        return Err(Error::Busy.into());
    }
    let (next, due) =
        settle_deadlines(room, sign, budget.get().min(N)).map_err(FundError::Deadline)?;
    let mut timer = local.accounting().timer().ok_or(Error::State)?;
    let progress = program_deadlines(sign, &mut **timer, next, due)?;
    if next.is_none() && !due && progress == DeadlineProgress::Armed {
        // There is no live Charge or Sign registration left to cover.
        // All publication of these local waits occurs on this processor.
        return Ok(match unsafe { timer.settle_idle() }? {
            ReminderProgress::Idle => DeadlineProgress::Idle,
            ReminderProgress::Armed => DeadlineProgress::Armed,
            ReminderProgress::AwaitInterrupt => DeadlineProgress::AwaitInterrupt,
            ReminderProgress::Recheck => DeadlineProgress::Recheck,
        });
    }
    Ok(progress)
}
