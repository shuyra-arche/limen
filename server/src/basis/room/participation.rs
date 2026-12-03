//! Closing one ordinary Room participation while preserving its original leave.

use super::{Error, Occupancy, ParticipationId, Placement, Queue, Room, RoomState, UnitScope};
use crate::metal::processor::treaty::{DispatchError, DispatchSet, ProcessorId};

/// Identifies one attachment, including its original Room and non-reused round.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Participation {
    room: UnitScope,
    id: ParticipationId,
}

impl Occupancy {
    pub fn participation(self) -> Participation {
        Participation {
            room: self.unit.scope(),
            id: self.participation,
        }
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
                state.participants[participation.id.slot] = None;
                Ok(())
            })
            .map_err(Error::Acquire)?
    }
}

impl RoomState {
    fn original_participant(&self, id: ParticipationId) -> Result<&super::Participant, Error> {
        self.participants
            .get(id.slot)
            .and_then(Option::as_ref)
            .filter(|participant| participant.round == id.round)
            .ok_or(Error::Gone)
    }

    fn begin_detach(&mut self, id: ParticipationId) -> Result<Option<Occupancy>, Error> {
        let participant = self.original_participant(id)?;
        if participant.queue != Queue::Ordinary {
            return Err(Error::Unsupported);
        }
        let occupied = participant.occupied.map(|slot| {
            let entry = self.units[slot]
                .as_ref()
                .expect("participant's original admission");
            let Placement::Occupied { occupancy, .. } = entry.placement else {
                unreachable!("participant's original occupancy")
            };
            occupancy
        });
        if !participant.detaching {
            self.participants[id.slot]
                .as_mut()
                .expect("original participant")
                .detaching = true;
            self.notify_dispatchers();
        }
        Ok(occupied)
    }

    fn check_detach(&self, id: ParticipationId, processor: ProcessorId) -> Result<(), Error> {
        let participant = self.original_participant(id)?;
        if participant.processor != processor {
            return Err(Error::Gone);
        }
        if !participant.detaching {
            return Err(Error::State);
        }
        if participant.occupied.is_some() {
            return Err(Error::Busy);
        }
        Ok(())
    }
}
