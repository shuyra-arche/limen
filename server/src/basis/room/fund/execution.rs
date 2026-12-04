//! Original native Fund receipt qualification and protected settlement.

use crate::metal::{
    chrono::treaty::MeterReceipt,
    processor::treaty::{DispatchSet, LeaveReceipt},
};

use super::{ChargeSettlement, Departure, FundId, PeriodKey, PeriodSettlement, RoomState};
use crate::basis::room::{Error, LeaveDestination, Occupancy, ParticipationId, Room};

impl Room {
    pub(crate) fn fund_identity(&self, participant: ParticipationId) -> FundId {
        FundId {
            room: self.unit_scope,
            participant,
        }
    }

    /// Observe the current window of the original idle funded participant.
    pub fn funded_period(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
        fund: FundId,
    ) -> Result<PeriodKey, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|state| state.funded_period(processor, fund))
            .map_err(Error::Acquire)?
    }

    /// Read the immutable settlement of a closed original window.
    pub fn closed_funded_period(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
        fund: FundId,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|state| state.closed_period(processor, fund, key))
            .map_err(Error::Acquire)?
    }
}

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
