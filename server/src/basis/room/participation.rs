//! Closing ordinary participation without losing the original occupancy.

use crate::{basis::unit::Queue, metal::processor::treaty::ProcessorId};

use super::{Error, Occupancy, ParticipationId, Placement, RoomState, state::Participant};

impl RoomState {
    fn original_participant(&self, id: ParticipationId) -> Result<&Participant, Error> {
        self.participants
            .get(id.slot)
            .and_then(Option::as_ref)
            .filter(|participant| participant.round == id.round)
            .ok_or(Error::Gone)
    }

    pub(super) fn begin_detach(&mut self, id: ParticipationId) -> Result<Option<Occupancy>, Error> {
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

    pub(super) fn check_detach(
        &self,
        id: ParticipationId,
        processor: ProcessorId,
    ) -> Result<(), Error> {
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

    /// Native callers checked the local dispatcher has no outstanding use.
    /// The Room's own check_detach must still hold in this same Turn.
    pub(super) fn commit_detach(&mut self, id: ParticipationId) {
        debug_assert!(
            self.original_participant(id)
                .is_ok_and(|p| p.detaching && p.occupied.is_none())
        );
        self.participants[id.slot] = None;
    }
}
