//! Bounded Room participation, Unit admission and exact execution occupancy.

mod admission;
mod fund;
mod identity;
mod occupancy;
mod participation;

pub use admission::Admissions;
pub(crate) use admission::ready::DispatchCandidate;
pub use admission::ready::IdleObservation;
use admission::ready::ReadyIndex;
use admission::{AdmissionStore, LeaveRequest, Placement};
pub(crate) use admission::{LeaveDestination, Processors};
pub use fund::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};
pub(crate) use fund::{FundedDeparture, FundedStack, Schedule};
use identity::OccupancyId;
pub(crate) use identity::ParticipationId;
pub use identity::{AdmissionId, FundId, Occupancy, Participation};
use participation::ParticipantStore;
pub use participation::Participants;

use super::unit::Scope as UnitScope;
use {
    crate::utils::sync::treaty::{TurnAcquireError, TurnLock},
    metal::processor::treaty::{DispatchError, DispatchIdentity, DispatchSet, ProcessorId},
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
    Opened,
    Closed,
}

#[cfg(limen_target)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum BootGate {
    Pending(ProcessorId),
    Sealed {
        kernel: (crate::basis::unit::UnitId, AdmissionId),
        user: crate::basis::unit::UnitId,
    },
    Serving {
        kernel: (crate::basis::unit::UnitId, AdmissionId),
        user: crate::basis::unit::UnitId,
    },
    Running,
}

pub(crate) struct RoomState {
    scope: UnitScope,
    admissions: AdmissionStore,
    participants: ParticipantStore,
    ready: ReadyIndex,
    #[cfg(limen_target)]
    boot: Option<BootGate>,
}

impl RoomState {
    fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        scope: UnitScope,
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
    ) -> Self {
        assert!(admissions.accepts() && participants.accepts());
        let (admissions, ready) = admissions.establish();
        Self {
            scope,
            admissions,
            participants: participants.establish(),
            ready,
            #[cfg(limen_target)]
            boot: None,
        }
    }
}

#[cfg(limen_target)]
impl RoomState {
    pub(crate) fn check_seal(&self, processor: ProcessorId) -> Result<(), Error> {
        match self.boot {
            Some(BootGate::Pending(original)) if original == processor => Ok(()),
            Some(BootGate::Sealed { .. } | BootGate::Serving { .. } | BootGate::Running) => {
                Err(Error::Gone)
            }
            _ => Err(Error::State),
        }
    }

    pub(crate) fn seal(
        &mut self,
        processor: ProcessorId,
        kernel: (crate::basis::unit::UnitId, AdmissionId),
        user: crate::basis::unit::UnitId,
    ) -> Result<(), Error> {
        self.check_seal(processor)?;
        self.boot = Some(BootGate::Sealed { kernel, user });
        Ok(())
    }

    /// Only an actual Current of the sole original admission can release
    /// ordinary service work. The first User remains individually reserved.
    pub(crate) fn open_services(
        &mut self,
        occupancy: Occupancy,
        target: crate::basis::unit::UnitId,
    ) -> Result<(), Error> {
        let Some(BootGate::Sealed { kernel, user }) = self.boot else {
            return Err(Error::State);
        };
        if user != target || kernel != (occupancy.unit(), occupancy.admission()) {
            return Err(Error::State);
        }
        self.check_continuing(occupancy)?;
        self.boot = Some(BootGate::Serving { kernel, user });
        Ok(())
    }

    pub(crate) fn submit_first_user<E>(
        &mut self,
        occupancy: Occupancy,
        user: crate::basis::unit::UnitId,
        submit: impl FnOnce(&mut Self) -> Result<AdmissionId, E>,
    ) -> Result<AdmissionId, E>
    where
        E: From<Error>,
    {
        let gate = self.boot;
        let qualified = Some(BootGate::Serving {
            kernel: (occupancy.unit(), occupancy.admission()),
            user,
        });
        if gate != qualified {
            return Err(Error::State.into());
        }
        self.check_continuing(occupancy)?;
        // No observer can see the open gate until this original Submit has
        // succeeded. An ordinary admission refusal preserves the startup gate.
        self.boot = Some(BootGate::Running);
        let result = submit(self);
        if result.is_err() {
            self.boot = gate;
        }
        result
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
            state: TurnLock::new(RoomState::new(unit_scope, admissions, participants)),
            dispatchers,
            settlement_nodes,
            unit_scope,
        }
    }

    #[cfg(limen_target)]
    pub(crate) fn defer_attachment(&mut self, processor: ProcessorId) {
        self.state.get_mut().boot = Some(BootGate::Pending(processor));
    }

    pub(crate) fn check_scope(&self, scope: UnitScope) -> Result<(), Error> {
        if self.unit_scope != scope {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(super) fn local_dispatcher(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<ProcessorId, Error> {
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(DispatchError::Context));
        }
        dispatchers.current_processor().map_err(Error::Dispatcher)
    }

    pub(crate) fn fund_identity(&self, participant: ParticipationId) -> FundId {
        FundId {
            room: self.unit_scope,
            participant,
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/room/state.rs"]
mod tests;
