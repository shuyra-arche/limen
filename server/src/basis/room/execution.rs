//! Native Room admission and the original local machine evidence.

use crate::{
    basis::unit::{Scope as UnitScope, UnitId},
    metal::{
        processor::treaty::{
            DispatchError, DispatchIdentity, DispatchSet, LeaveReceipt, ProcessorId,
        },
        sync::treaty::TurnLock,
    },
};

use super::{
    AdmissionId, Admissions, Error, IdleObservation, Occupancy, Participants, Participation,
    RoomState,
};

/// Independently supplied admissions and participants for one dispatcher scope.
pub struct Room {
    pub(crate) state: TurnLock<RoomState>,
    pub(crate) dispatchers: DispatchIdentity,
    pub(crate) settlement_nodes: usize,
    pub(super) unit_scope: UnitScope,
}

impl Room {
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

    /// Observe the original participant's empty compatible queue. Platforms
    /// use the observation to recheck publication during actual idle wait.
    pub fn observe_idle(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<Option<IdleObservation>, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|room| room.observe_idle(processor))
            .map_err(Error::Acquire)?
    }

    /// Release this exact admission before its first Occupy. A suspended
    /// continuation still needs its original return or settlement path.
    pub fn withdraw_unstarted(&self, unit: UnitId, admission: AdmissionId) -> Result<(), Error> {
        self.check_scope(unit.scope())?;
        self.state
            .acquire(|room| room.withdraw_unstarted(unit, admission))
            .map_err(Error::Acquire)?
    }

    pub(super) fn local_dispatcher(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<ProcessorId, Error> {
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(DispatchError::Context));
        }
        let (processor, _) = dispatchers
            .current_dispatcher()
            .map_err(Error::Dispatcher)?;
        Ok(processor)
    }
}

impl Room {
    /// Observe the current attachment from the local resident dispatcher.
    pub fn local_participation(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<Participation, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|state| {
                Ok(Participation {
                    room: self.unit_scope,
                    id: state.participation(processor).ok_or(Error::Gone)?,
                })
            })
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

    /// Remove the closed attachment on its original resident dispatcher stack.
    /// The Executor and its machine resources stay resident. The platform
    /// retains its existing clock service, notification and recovery duties.
    pub fn detach(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
        participation: Participation,
    ) -> Result<(), Error> {
        self.check_scope(participation.room)?;
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(DispatchError::Context));
        }
        let (processor, local) = dispatchers
            .resident_dispatcher()
            .map_err(Error::Dispatcher)?;
        self.state
            .acquire(|state| {
                state.check_detach(participation.id, processor)?;
                if local.running().is_some()
                    || local.stopped().is_some()
                    || !local.accounting().available()
                {
                    return Err(Error::Busy);
                }
                state.commit_detach(participation.id);
                Ok(())
            })
            .map_err(Error::Acquire)?
    }
}

impl RoomState {
    pub(crate) fn vacate(&mut self, receipt: LeaveReceipt<Occupancy>) -> Result<(), Error> {
        self.check_unfunded(receipt.occupancy())?;
        self.commit_leave(receipt.occupancy())
    }
}
