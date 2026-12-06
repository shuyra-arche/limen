//! Participant identity, independent admission gate and exact reverse occupancy.

use crate::metal::processor::treaty::{DispatchError, DispatchSet, ProcessorId};
use core::num::NonZeroU64;

use super::{
    Class, Error, Gate, Occupancy, Participation, ParticipationId, Placement, Room, RoomState,
    fund::Fund,
};

pub(super) enum ParticipationClass {
    Ordinary,
    Funded(Fund),
}

pub(super) struct Participant {
    pub(super) round: NonZeroU64,
    pub(super) processor: ProcessorId,
    pub(super) gate: Gate,
    pub(super) occupied: Option<usize>,
    class: ParticipationClass,
}

impl Participant {
    pub(super) fn new(
        processor: ProcessorId,
        round: NonZeroU64,
        class: ParticipationClass,
    ) -> Self {
        Self {
            round,
            processor,
            gate: Gate::Open,
            occupied: None,
            class,
        }
    }

    pub(super) fn class(&self) -> Class {
        match &self.class {
            ParticipationClass::Ordinary => Class::Ordinary,
            ParticipationClass::Funded(fund) => Class::Funded(fund.identity()),
        }
    }

    pub(super) fn fund(&self) -> Option<&Fund> {
        match &self.class {
            ParticipationClass::Ordinary => None,
            ParticipationClass::Funded(fund) => Some(fund),
        }
    }

    pub(super) fn fund_mut(&mut self) -> Option<&mut Fund> {
        match &mut self.class {
            ParticipationClass::Ordinary => None,
            ParticipationClass::Funded(fund) => Some(fund),
        }
    }

    pub(super) fn into_fund(self) -> Option<Fund> {
        match self.class {
            ParticipationClass::Ordinary => None,
            ParticipationClass::Funded(fund) => Some(fund),
        }
    }
}

/// Stable storage for actual Room participants.
pub struct Participants<const CAPACITY: usize> {
    entries: [Option<Participant>; CAPACITY],
}

impl<const CAPACITY: usize> Participants<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; CAPACITY],
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0 && self.entries.iter().all(Option::is_none)
    }

    pub(super) fn establish(&'static mut self) -> ParticipantStore {
        ParticipantStore {
            entries: &mut self.entries,
            next: Some(NonZeroU64::MIN),
        }
    }
}

impl<const CAPACITY: usize> Default for Participants<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct ParticipantStore {
    pub(super) entries: &'static mut [Option<Participant>],
    next: Option<NonZeroU64>,
}

impl ParticipantStore {
    pub(super) fn original(&self, id: ParticipationId) -> Result<&Participant, Error> {
        self.entries
            .get(id.slot)
            .and_then(Option::as_ref)
            .filter(|participant| participant.round == id.round)
            .ok_or(Error::Gone)
    }

    pub(super) fn original_mut(&mut self, id: ParticipationId) -> Result<&mut Participant, Error> {
        self.entries
            .get_mut(id.slot)
            .and_then(Option::as_mut)
            .filter(|participant| participant.round == id.round)
            .ok_or(Error::Gone)
    }
}

impl RoomState {
    /// Called after the trusted entry has established the Executor.
    pub(crate) fn attach(&mut self, processor: ProcessorId) -> Result<(), Error> {
        let position = self.attachment_position(processor)?;
        self.install_participant(
            position,
            Participant::new(processor, position.round, ParticipationClass::Ordinary),
        );
        Ok(())
    }

    pub(crate) fn attachment_position(
        &self,
        processor: ProcessorId,
    ) -> Result<ParticipationId, Error> {
        if self.participation(processor).is_some() {
            return Err(Error::Busy);
        }
        let slot = self
            .participants
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let round = self.participants.next.ok_or(Error::IdentityExhausted)?;
        Ok(ParticipationId { slot, round })
    }

    pub(super) fn install_participant(&mut self, id: ParticipationId, participant: Participant) {
        debug_assert_eq!(self.participants.next, Some(id.round));
        debug_assert_eq!(participant.round, id.round);
        debug_assert!(self.participants.entries[id.slot].is_none());
        self.participants.entries[id.slot] = Some(participant);
        self.participants.next = id.round.checked_add(1);
        self.notify_dispatchers();
    }

    pub(super) fn participation(&self, processor: ProcessorId) -> Option<ParticipationId> {
        self.participants
            .entries
            .iter()
            .enumerate()
            .find_map(|(slot, entry)| {
                let participant = entry.as_ref()?;
                (participant.processor == processor).then_some(ParticipationId {
                    slot,
                    round: participant.round,
                })
            })
    }

    pub(super) fn available(
        &self,
        processor: ProcessorId,
        class: Class,
    ) -> Result<ParticipationId, Error> {
        let participation = self.participation(processor).ok_or(Error::Unsupported)?;
        let participant = self.participants.entries[participation.slot]
            .as_ref()
            .expect("participant");
        if participant.gate != Gate::Open || participant.occupied.is_some() {
            return Err(Error::Busy);
        }
        if participant.class() != class {
            return Err(Error::Unsupported);
        }
        Ok(participation)
    }

    pub(super) fn begin_detach(&mut self, id: ParticipationId) -> Result<Option<Occupancy>, Error> {
        let participant = self.participants.original(id)?;
        if participant.class() != Class::Ordinary {
            return Err(Error::Unsupported);
        }
        let occupied = participant.occupied.map(|slot| {
            let entry = self.admissions.entries[slot]
                .as_ref()
                .expect("participant's original admission");
            let Placement::Occupied { occupancy, .. } = entry.placement else {
                unreachable!("participant's original occupancy")
            };
            assert!(occupancy.participation == id);
            assert_eq!(occupancy.processor, participant.processor);
            occupancy
        });
        if participant.gate == Gate::Open {
            self.participants.entries[id.slot]
                .as_mut()
                .expect("original participant")
                .gate = Gate::Shutting;
            self.notify_dispatchers();
        }
        Ok(occupied)
    }

    pub(super) fn check_detach(
        &self,
        id: ParticipationId,
        processor: ProcessorId,
    ) -> Result<(), Error> {
        let participant = self.participants.original(id)?;
        if participant.processor != processor {
            return Err(Error::Gone);
        }
        if participant.class() != Class::Ordinary {
            return Err(Error::Unsupported);
        }
        if participant.gate != Gate::Shutting {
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
            self.participants
                .original(id)
                .is_ok_and(|p| p.gate == Gate::Shutting && p.occupied.is_none())
        );
        self.participants.entries[id.slot] = None;
    }
}

impl Room {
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
