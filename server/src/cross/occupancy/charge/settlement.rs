//! Confirm and settle the original Charge, Meter and Leave exactly once.
use super::{FundError, Reason as Error, dispatcher};
use crate::cross::continuation::{UnitPool, with_unit_room};
use {
    crate::{
        basis::{
            room::{ChargeSettlement, Class, FundId, FundedDeparture, Occupancy, Room, RoomState},
            sign::{DeadlineFailure, Deadlines, Sign},
            unit::{End, FundedWaitOutcome},
        },
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::{
        chrono::treaty::MeterReceipt,
        processor::treaty::{DispatchSet, LeaveReceipt, LocalExecution, MeterExit},
    },
};

fn confirm_timer(local: &LocalExecution<'_, Occupancy>) -> Result<(), FundError> {
    let mut timer = local.accounting().timer().ok_or(Error::State)?;
    if timer.pending_effect()?.is_some() {
        timer.confirm_effect()?;
    }
    Ok(())
}

pub fn vacate_funded(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    occupancy: Occupancy,
) -> Result<ChargeSettlement, FundError> {
    settle_funded::<0>(units, room, dispatchers, fund, occupancy, None)
}

/// Settle the original Charge, Meter and Leave, using the original Sign for
/// a deferred funded wait. A deferred wait with the wrong Sign leaves the receipts available.
pub fn vacate_funded_with_sign<const N: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    occupancy: Occupancy,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<ChargeSettlement, FundError> {
    settle_funded(units, room, dispatchers, fund, occupancy, Some(sign))
}

/// Only a future deadline needs a Sign slot. Expired and refused waits
/// both return to Ready, with distinct replies for the original Unit.
fn settle_deferred<const N: usize>(
    room: &mut RoomState,
    deadlines: &mut Deadlines<Occupancy, N>,
    fund: FundId,
    leave: LeaveReceipt<Occupancy>,
    meter: &MeterReceipt<Occupancy>,
    deadline: Option<u64>,
) -> Result<(ChargeSettlement, FundedWaitOutcome), Error> {
    let outcome = match deadline {
        None => FundedWaitOutcome::Accepted,
        Some(count) => match deadlines.reserve(leave.occupancy(), count) {
            Ok(pending) => {
                let departure = FundedDeparture::DeferredWait(pending.id());
                let settled = room.settle_funded(fund, leave, meter, departure)?;
                pending.commit();
                return Ok((settled, FundedWaitOutcome::Accepted));
            }
            Err(DeadlineFailure::Capacity) => FundedWaitOutcome::Capacity,
            Err(DeadlineFailure::IdentityExhausted) => FundedWaitOutcome::IdentityExhausted,
            Err(DeadlineFailure::Gone) => return Err(Error::Gone),
            Err(DeadlineFailure::NotDue | DeadlineFailure::AlreadyDue) => return Err(Error::State),
        },
    };
    let settled = room.settle_funded(fund, leave, meter, FundedDeparture::DeferredReady)?;
    Ok((settled, outcome))
}

fn settle_funded<const N: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    occupancy: Occupancy,
    sign: Option<&Sign<'_, N, Occupancy>>,
) -> Result<ChargeSettlement, FundError> {
    room.check_scope(units.scope).map_err(Error::from)?;
    let (processor, local) = dispatcher(room, dispatchers, fund)?;
    let leave = local
        .stopped()
        .filter(|leave| leave.occupancy() == occupancy)
        .ok_or(Error::Gone)?;
    let closed = local.accounting().closed(occupancy).ok_or(Error::Gone)?;
    if let Some(MeterExit::Deadline(count)) = closed.result {
        let sign = sign.ok_or(Error::Unsupported)?;
        if leave.suspended() || leave.unused() || leave.preparation_denied() || leave.discarded() {
            return Err(Error::State.into());
        }
        // A retry may supply different identifiers. Do not change its timer
        // or Sign before checking the original local owners.
        room.state
            .acquire(|room| {
                room.check_funded(fund, occupancy)?;
                if room.fund(processor, fund)?.sign != sign.identity() {
                    return Err(crate::basis::room::Error::Timing);
                }
                Ok(())
            })
            .map_err(Error::from)?
            .map_err(Error::from)?;
        confirm_timer(&local)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&units.state).expect("Unit owner");
        plan.insert(&room.state).expect("Room owner");
        plan.insert(&sign.deadlines).expect("Sign owner");
        let result = plan
            .acquire(TurnMode::Slow, |held| {
                if held
                    .access(&units.state)
                    .expect("original Unit")
                    .live(occupancy.unit())?
                    .0
                    .class
                    != Class::Funded(fund)
                {
                    return Err(Error::Gone);
                }
                let (room, deadlines) = held
                    .access_pair(&room.state, &sign.deadlines)
                    .expect("Room and Sign");
                room.check_funded(fund, occupancy)?;
                let now = sign.clock.sample().ok_or(Error::Timing)?.count();
                let (settled, outcome) = settle_deferred(
                    room,
                    deadlines,
                    fund,
                    leave,
                    &closed.receipt,
                    (now < count).then_some(count),
                )?;
                held.access(&units.state)
                    .expect("original Unit")
                    .complete_funded_wait(occupancy.unit(), outcome);
                drop(closed);
                local.settle_meter(leave);
                Ok(settled)
            })
            .map_err(Error::from)??;
        return Ok(result);
    }
    let departure = match (
        closed.result,
        leave.suspended(),
        leave.unused(),
        leave.preparation_denied(),
        leave.discarded(),
    ) {
        (None, true, false, false, false) => FundedDeparture::Interrupted,
        (None, false, true, false, false) => FundedDeparture::Unused,
        (None, false, false, true, false) => FundedDeparture::PreparationDenied,
        (Some(MeterExit::Returned(_)), false, false, false, false) => FundedDeparture::Returned,
        #[cfg(limen_target)]
        (Some(MeterExit::UserFault { .. }), false, false, false, false) if leave.cooperative() => {
            FundedDeparture::Returned
        }
        #[cfg(limen_target)]
        (Some(MeterExit::UserYielded), false, false, false, false) if leave.cooperative() => {
            FundedDeparture::UserYielded
        }
        // Cooperative Wait already published its exact destination with
        // Sign before physically leaving the Unit.
        (None, false, false, false, false) => FundedDeparture::PublishedWait,
        _ => return Err(Error::State.into()),
    };
    room.state
        .acquire(|room| room.check_funded(fund, occupancy))
        .map_err(Error::from)?
        .map_err(Error::from)?;
    confirm_timer(&local)?;
    let result = with_unit_room(units, room, |units, room| {
        let (binding, _) = units.live(occupancy.unit())?;
        if binding.class != Class::Funded(fund) {
            return Err(Error::Gone);
        }
        let result = room.settle_funded(fund, leave, &closed.receipt, departure)?;
        let end = match closed.result {
            Some(MeterExit::Returned(value)) => Some(End::Returned { value }),
            #[cfg(limen_target)]
            Some(MeterExit::UserFault { pc, page }) => {
                use crate::basis::unit::{ExecutionCause, ExecutionFault, FaultReason};
                Some(End::Faulted(ExecutionFault {
                    instruction: pc.map(metal::model::InternalAddress::new),
                    cause: if page {
                        ExecutionCause::Page
                    } else {
                        ExecutionCause::Other
                    },
                    reason: FaultReason::NoRecoveryPath,
                }))
            }
            _ => None,
        };
        if let Some(end) = end {
            units
                .begin_end(occupancy.unit(), end)
                .expect("original live Unit");
        }
        drop(closed);
        local.settle_meter(leave);
        Ok(result)
    })?;
    Ok(result)
}
