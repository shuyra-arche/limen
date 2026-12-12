//! Qualify and settle the original Fund's machine receipts.

use {
    crate::{
        basis::{
            room::{Error, LeaveDestination, LeaveRequest, Occupancy, Placement},
            sign::DeadlineId,
        },
        utils::identity::treaty::Slot,
    },
    metal::{chrono::treaty::MeterReceipt, processor::treaty::LeaveReceipt},
};

use super::{ChargeSettlement, FundId, FundedStack, RoomState};

/// The dispatcher selects a successor of the actual machine departure.
/// Deferred waits left cooperatively before registering with Sign.
#[derive(Clone, Copy)]
pub(crate) enum FundedDeparture {
    Interrupted,
    Unused,
    PreparationDenied,
    DeferredReady,
    DeferredWait(DeadlineId),
    PublishedWait,
    Returned,
    #[cfg(limen_target)]
    UserYielded,
}

impl RoomState {
    pub(crate) fn settle_funded(
        &mut self,
        fund: FundId,
        leave: LeaveReceipt<Occupancy>,
        meter: &MeterReceipt<Occupancy>,
        departure: FundedDeparture,
    ) -> Result<ChargeSettlement, Error> {
        let occupancy = leave.occupancy();
        let slot = self.funded_departure(fund, occupancy)?;
        if meter.occupancy() != occupancy {
            return Err(Error::Gone);
        }
        if leave.unused() != meter.is_unused() || leave.discarded() {
            return Err(Error::State);
        }
        let evidence = meter.evidence().ok_or(Error::Timing)?;
        let settlement = self
            .periods(occupancy.participation)
            .settlement(occupancy, evidence)?;
        if leave.suspended() != matches!(departure, FundedDeparture::Interrupted)
            || leave.unused() != matches!(departure, FundedDeparture::Unused)
            || leave.preparation_denied() != matches!(departure, FundedDeparture::PreparationDenied)
        {
            return Err(Error::State);
        }
        self.commit_funded(slot, settlement, departure)
    }

    /// The exact charge and its machine receipts were checked in this Turn.
    /// A rejection still leaves the original occupancy and charge in place.
    pub(super) fn commit_funded(
        &mut self,
        slot: Slot,
        settlement: ChargeSettlement,
        departure: FundedDeparture,
    ) -> Result<ChargeSettlement, Error> {
        let occupancy = settlement.occupancy;
        let (destination, stack) = match departure {
            FundedDeparture::Interrupted => (
                Some(LeaveDestination::Ready),
                Some(FundedStack::Interrupted),
            ),
            FundedDeparture::Unused | FundedDeparture::PreparationDenied => {
                (Some(LeaveDestination::Ready), None)
            }
            FundedDeparture::DeferredReady => {
                (Some(LeaveDestination::Ready), Some(FundedStack::Deadline))
            }
            FundedDeparture::DeferredWait(registration) => (
                Some(LeaveDestination::Wait(registration)),
                Some(FundedStack::Deadline),
            ),
            FundedDeparture::PublishedWait => {
                if !matches!(
                    self.admissions.get(slot).placement,
                    Placement::Occupied {
                        leave: Some(LeaveRequest::Wait { .. }),
                        ..
                    }
                ) {
                    return Err(Error::State);
                }
                (None, Some(FundedStack::Deadline))
            }
            FundedDeparture::Returned => (Some(LeaveDestination::Release), None),
            #[cfg(limen_target)]
            FundedDeparture::UserYielded => (
                Some(LeaveDestination::Ready),
                Some(FundedStack::Interrupted),
            ),
        };
        if let Some(destination) = destination {
            self.request_leave(occupancy, destination)?;
        }

        let index = occupancy.participation;
        let id = self.periods(index).identity();
        self.commit_leave(occupancy)
            .expect("exact funded departure");
        self.periods_mut(index).settle(settlement);
        if let Some(stack) = stack {
            self.admissions.get_mut(slot).set_funded_stack(id, stack);
        }
        Ok(settlement)
    }
}
