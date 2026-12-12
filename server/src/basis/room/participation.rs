//! Participant identity, independent admission gate and exact reverse occupancy.

use core::{mem, num::NonZeroU64};

use {
    crate::{
        index::{Link, Tree},
        utils::identity::treaty::Slot,
    },
    metal::processor::treaty::{DispatchError, DispatchSet, ProcessorId},
};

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
    pub(super) occupied: Option<Slot>,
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
            gate: Gate::Opened,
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

enum ParticipantEntry {
    Free { next: Option<Slot> },
    Active(Participant),
}

/// Stable, caller-supplied storage for participants and their ProcessorId index.
pub struct Participants<const CAPACITY: usize> {
    entries: [ParticipantEntry; CAPACITY],
    links: [Link; CAPACITY],
    next_round: Option<NonZeroU64>,
}

impl<const CAPACITY: usize> Participants<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { ParticipantEntry::Free { next: None } }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
            next_round: Some(NonZeroU64::MIN),
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0
            && CAPACITY.checked_sub(1).and_then(Slot::new).is_some()
            && self
                .entries
                .iter()
                .all(|entry| matches!(entry, ParticipantEntry::Free { .. }))
            && self.links.iter().all(|link| *link == Link::EMPTY)
    }

    pub(super) fn establish(&'static mut self) -> ParticipantStore {
        let mut free = None;
        for (index, entry) in self.entries.iter_mut().enumerate().rev() {
            let slot = Slot::new(index).expect("participant capacity checked");
            *entry = ParticipantEntry::Free { next: free };
            free = Some(slot);
        }
        ParticipantStore {
            entries: &mut self.entries,
            tree: Tree::new(&mut self.links),
            free,
            next_round: &mut self.next_round,
        }
    }
}

impl<const CAPACITY: usize> Default for Participants<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct ParticipantStore {
    entries: &'static mut [ParticipantEntry],
    tree: Tree,
    free: Option<Slot>,
    next_round: &'static mut Option<NonZeroU64>,
}

impl ParticipantStore {
    fn get(&self, slot: Slot) -> &Participant {
        match &self.entries[slot.index()] {
            ParticipantEntry::Active(participant) => participant,
            ParticipantEntry::Free { .. } => unreachable!("indexed participant slot is free"),
        }
    }

    pub(super) fn original(&self, id: ParticipationId) -> Result<&Participant, Error> {
        match self.entries.get(id.slot.index()) {
            Some(ParticipantEntry::Active(participant)) if participant.round == id.round => {
                Ok(participant)
            }
            _ => Err(Error::Gone),
        }
    }

    pub(super) fn original_mut(&mut self, id: ParticipationId) -> Result<&mut Participant, Error> {
        match self.entries.get_mut(id.slot.index()) {
            Some(ParticipantEntry::Active(participant)) if participant.round == id.round => {
                Ok(participant)
            }
            _ => Err(Error::Gone),
        }
    }

    /// Remove only the exact round and return its slot to the prepaid free chain.
    pub(super) fn remove(&mut self, id: ParticipationId) -> Participant {
        // Active slots and tree members are one invariant; the original
        // round establishes membership without a second ProcessorId search.
        self.original(id).expect("original participant");
        self.tree.remove(id.slot);
        let next = self.free;
        let entry = mem::replace(
            &mut self.entries[id.slot.index()],
            ParticipantEntry::Free { next },
        );
        self.free = Some(id.slot);
        match entry {
            ParticipantEntry::Active(participant) => participant,
            ParticipantEntry::Free { .. } => unreachable!("removed participant was active"),
        }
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
        #[cfg(limen_target)]
        if matches!(self.boot, Some(super::BootGate::Pending(_))) {
            return Err(Error::State);
        }
        if self
            .participants
            .tree
            .find(|slot| {
                processor
                    .get()
                    .cmp(&self.participants.get(slot).processor.get())
            })
            .is_some()
        {
            return Err(Error::Busy);
        }
        let slot = self.participants.free.ok_or(Error::Capacity)?;
        let round = (*self.participants.next_round).ok_or(Error::IdentityExhausted)?;
        Ok(ParticipationId { slot, round })
    }

    pub(super) fn install_participant(&mut self, id: ParticipationId, participant: Participant) {
        debug_assert_eq!(*self.participants.next_round, Some(id.round));
        debug_assert_eq!(participant.round, id.round);
        let slot = self.participants.free.expect("preflight participant slot");
        assert_eq!(slot, id.slot);
        let position = self
            .participants
            .tree
            .prepare(|other| {
                participant
                    .processor
                    .get()
                    .cmp(&self.participants.get(other).processor.get())
            })
            .expect("preflight unique ProcessorId");
        let next = match &self.participants.entries[slot.index()] {
            ParticipantEntry::Free { next } => *next,
            ParticipantEntry::Active(_) => unreachable!("free chain points to active participant"),
        };

        self.participants.free = next;
        self.participants.entries[slot.index()] = ParticipantEntry::Active(participant);
        self.participants.tree.insert(slot, position);
        *self.participants.next_round = id.round.checked_add(1);
        self.notify_dispatchers();
    }

    pub(super) fn participation(&self, processor: ProcessorId) -> Option<ParticipationId> {
        let slot = self.participants.tree.find(|other| {
            processor
                .get()
                .cmp(&self.participants.get(other).processor.get())
        })?;
        Some(ParticipationId {
            slot,
            round: self.participants.get(slot).round,
        })
    }

    pub(super) fn available(
        &self,
        processor: ProcessorId,
        class: Class,
    ) -> Result<ParticipationId, Error> {
        let participation = self.participation(processor).ok_or(Error::Unsupported)?;
        let participant = self.participants.original(participation)?;
        if participant.gate != Gate::Opened || participant.occupied.is_some() {
            return Err(Error::Busy);
        }
        if participant.class() != class {
            return Err(Error::Unsupported);
        }
        Ok(participation)
    }

    pub(super) fn begin_detach(&mut self, id: ParticipationId) -> Result<Option<Occupancy>, Error> {
        let (class, processor, gate, occupied_slot) = {
            let participant = self.participants.original(id)?;
            (
                participant.class(),
                participant.processor,
                participant.gate,
                participant.occupied,
            )
        };
        if class != Class::Ordinary {
            return Err(Error::Unsupported);
        }
        let occupied = occupied_slot.map(|slot| {
            let entry = self.admissions.get(slot);
            let Placement::Occupied { occupancy, .. } = entry.placement else {
                unreachable!("participant's original occupancy")
            };
            assert_eq!(occupancy.participation, id);
            assert_eq!(occupancy.processor, processor);
            occupancy
        });
        if gate == Gate::Opened {
            self.participants.original_mut(id)?.gate = Gate::Closed;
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
        if participant.gate != Gate::Closed {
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
                .is_ok_and(|participant| participant.gate == Gate::Closed
                    && participant.occupied.is_none())
        );
        let _ = self.participants.remove(id);
    }
}

impl Room {
    /// Close this ordinary attachment to new entry. Return any original
    /// occupancy: an entered dispatch still owes Leave; an unentered
    /// preparation may instead be withdrawn by its original dispatcher.
    pub fn begin_detach(&self, participation: Participation) -> Result<Option<Occupancy>, Error> {
        self.check_scope(participation.room)?;
        self.state
            .acquire(|state| state.begin_detach(participation.id))
            .map_err(Error::Acquire)?
    }

    /// Observe the current attachment from the local resident dispatcher.
    pub fn local_participation(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<Participation, Error> {
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(DispatchError::Context));
        }
        // Observing an existing attachment needs its resident identity,
        // not the Direct/Bare profile required by ordinary early attachment.
        let processor = dispatchers
            .resident_processor()
            .map_err(Error::Dispatcher)?;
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

#[cfg(test)]
#[path = "../../../tests/basis/room/participant_index.rs"]
mod tests;
