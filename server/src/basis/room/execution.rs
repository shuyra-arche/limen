//! Room operations that require the current resident dispatcher.

use super::{
    Error, FundId, IdleObservation, Occupancy, Participation, PeriodKey, PeriodSettlement, Room,
};
use crate::metal::processor::treaty::{DispatchError, DispatchSet, ProcessorId};

impl Room {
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

    pub(super) fn local_dispatcher(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<ProcessorId, Error> {
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(DispatchError::Context));
        }
        dispatchers.current_processor().map_err(Error::Dispatcher)
    }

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
