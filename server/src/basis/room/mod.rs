//! Bounded Room participation, Unit admission and exact execution occupancy.

mod identity;
use identity::OccupancyId;
pub(crate) use identity::ParticipationId;
pub use identity::{AdmissionId, FundId, Occupancy, Participation};

mod execution;
mod fund;
mod participation;
mod state;
mod wait;

pub use fund::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};
pub(crate) use fund::{FundedStack, Schedule};
pub use state::{Admissions, IdleObservation, Participants};
pub(crate) use state::{DispatchCandidate, LeaveDestination, Processors, RoomState};
use state::{LeaveRequest, Placement};

use super::unit::{Scope as UnitScope, UnitId};
use crate::metal::{
    processor::treaty::{DispatchError, DispatchIdentity, LeaveReceipt},
    sync::treaty::{TurnAcquireError, TurnLock},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Dispatcher(DispatchError),
    Busy,
    Capacity,
    Gone,
    State,
    Unsupported,
    Budget,
    Timing,
}

/// Independently supplied admissions and participants for one dispatcher scope.
pub struct Room {
    pub(crate) state: TurnLock<RoomState>,
    pub(crate) dispatchers: DispatchIdentity,
    pub(crate) settlement_nodes: usize,
    pub(super) unit_scope: UnitScope,
}

impl Room {
    #[cfg_attr(
        not(limen_target),
        expect(
            dead_code,
            reason = "the kernel major supplies a resident dispatcher for the Room"
        )
    )]
    pub(crate) fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        unit_scope: UnitScope,
        dispatchers: DispatchIdentity,
        settlement_nodes: usize,
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
    ) -> Self {
        Self {
            state: TurnLock::new(RoomState::new(admissions, participants)),
            dispatchers,
            settlement_nodes,
            unit_scope,
        }
    }

    pub(crate) fn check_scope(&self, scope: UnitScope) -> Result<(), Error> {
        if self.unit_scope != scope {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(crate) fn fund_identity(&self, participant: ParticipationId) -> FundId {
        FundId {
            room: self.unit_scope,
            participant,
        }
    }

    /// Release this exact admission before its first Occupy. A suspended
    /// continuation still needs its original return or settlement path.
    pub fn withdraw_unstarted(&self, unit: UnitId, admission: AdmissionId) -> Result<(), Error> {
        self.check_scope(unit.scope())?;
        self.state
            .acquire(|room| room.withdraw_unstarted(unit, admission))
            .map_err(Error::Acquire)?
    }

    /// Close this ordinary attachment to new dispatches. An existing dispatch
    /// still owes its original Leave. Its owner may use the returned occupancy
    /// to request a qualified stop, or wait for a cooperative return.
    /// Repeating the operation observes the remaining obligation.
    pub fn begin_detach(&self, participation: Participation) -> Result<Option<Occupancy>, Error> {
        self.check_scope(participation.room)?;
        self.state
            .acquire(|state| state.begin_detach(participation.id))
            .map_err(Error::Acquire)?
    }
}

impl RoomState {
    pub(crate) fn vacate(&mut self, receipt: LeaveReceipt<Occupancy>) -> Result<(), Error> {
        self.check_unfunded(receipt.occupancy())?;
        self.commit_leave(receipt.occupancy())
    }
}
