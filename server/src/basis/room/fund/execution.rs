//! Qualify and settle the original Fund's machine receipts.

use crate::metal::{chrono::treaty::MeterReceipt, processor::treaty::LeaveReceipt};

use super::{ChargeSettlement, Departure, FundId, RoomState};
use crate::basis::room::{Error, LeaveDestination, Occupancy};

impl RoomState {
    /// A new destination is supplied for a stop or terminal return.
    /// None consumes only an already published Wait and a cooperative Leave.
    pub(crate) fn settle_funded(
        &mut self,
        fund: FundId,
        leave: LeaveReceipt<Occupancy>,
        meter: &MeterReceipt<Occupancy>,
        destination: Option<LeaveDestination>,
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
        let departure = if leave.suspended() {
            Departure::Interrupted
        } else if leave.unused() {
            Departure::Unused
        } else if matches!(
            destination,
            None | Some(LeaveDestination::Wait(_) | LeaveDestination::Ready)
        ) {
            Departure::Deadline
        } else {
            Departure::Returned
        };
        self.commit_funded(occupancy, slot, evidence, departure, destination)
    }
}
