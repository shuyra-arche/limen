//! Bounded Room participation, Unit admission and exact execution occupancy.

mod admission;
mod execution;
mod fund;
mod identity;
mod occupancy;
mod participation;
mod ready;
mod wait;

use admission::{AdmissionStore, LeaveRequest, Placement};
pub use admission::Admissions;
pub(crate) use admission::{LeaveDestination, Processors};
pub use fund::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};
pub(crate) use fund::{FundedStack, Schedule};
use identity::OccupancyId;
pub(crate) use identity::ParticipationId;
pub use identity::{AdmissionId, FundId, Occupancy, Participation};
use participation::ParticipantStore;
pub use participation::Participants;
pub(crate) use ready::DispatchCandidate;
pub use ready::IdleObservation;
use ready::ReadyIndex;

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
    IdentityExhausted,
    Gone,
    State,
    Unsupported,
    Budget,
    Timing,
}

/// The immutable dispatch class appointed at Unit creation. Room owns its
/// interpretation and the actual admission and funded material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Class {
    Ordinary,
    Funded(FundId),
}

/// Closing a gate forbids new admission or occupancy, not original settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Open,
    Shutting,
}

pub(crate) struct RoomState {
    admissions: AdmissionStore,
    participants: ParticipantStore,
    ready: ReadyIndex,
}

impl RoomState {
    fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
    ) -> Self {
        assert!(admissions.accepts() && participants.accepts());
        let (admissions, ready) = admissions.establish();
        Self {
            admissions,
            participants: participants.establish(),
            ready,
        }
    }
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

#[cfg(test)]
#[path = "../../../tests/basis/room/state.rs"]
mod tests;
