//! Prepaid discovery of the exact Unit generations admitted to one Deck.

use super::super::{Phase, State};
use super::{DeckId, DeckLocator, Nest};
use crate::{
    basis::{nest::Error, unit::UnitId},
    utils::identity::treaty::{Entry, GenerationTable, Key, Reservation, ReserveError},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Member {
    deck: DeckId,
    unit: UnitId,
}

/// One record per simultaneous Unit link. Records are retired by the
/// original Unit publication rollback or Ended commit.
pub struct MemberStorage<const N: usize>([Entry<Member>; N]);

impl<const N: usize> MemberStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}

impl<const N: usize> Default for MemberStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct Members {
    records: GenerationTable<'static, usize, Member>,
}

impl Members {
    pub(crate) fn reserve(&mut self) -> Result<Reservation<usize>, Error> {
        self.records.reserve().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })
    }

    pub(crate) fn publish(
        &mut self,
        reservation: Reservation<usize>,
        deck: DeckId,
        unit: UnitId,
    ) -> Key<usize> {
        let key = reservation.key();
        self.records
            .publish(reservation, Member { deck, unit })
            .expect("original reserved member");
        key
    }

    pub(crate) fn cancel(&mut self, reservation: Reservation<usize>) {
        let returned = self
            .records
            .cancel(reservation)
            .expect("original private member");
        self.records.release(returned).expect("cancelled member");
    }

    pub(crate) fn remove(
        &mut self,
        key: Key<usize>,
        deck: DeckId,
        unit: UnitId,
    ) -> Result<(), Error> {
        if self.records.get(key) != Some(&Member { deck, unit }) {
            return Err(Error::Gone);
        }
        self.records.detach(key).expect("original member");
        let (done, _) = self.records.reclaim(key).expect("detached member");
        self.records.release(done).expect("completed member");
        Ok(())
    }
}

impl Nest {
    /// Supply a membership directory before the Nest is first published.
    /// Ordinary trusted Nest construction can still use the counted profile.
    pub fn track_members<const N: usize>(
        &mut self,
        storage: &'static mut MemberStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let state = self.state.get_mut();
        if state.generation.is_some() || state.decks.members.is_some() {
            return Err(Error::State);
        }
        state.decks.members = Some(Members {
            records: GenerationTable::new(scope, &mut storage.0).map_err(|_| Error::Capacity)?,
        });
        Ok(())
    }
}

impl super::super::State {
    /// Snapshot the original retained Unit generations when a directory is
    /// supplied. The counted profile is only usable with an open subject
    /// selection; source_audience still rejects an unprovable closed selection.
    pub(crate) fn shared_members<const N: usize>(
        &mut self,
        deck: DeckId,
    ) -> Result<(usize, Option<[Option<UnitId>; N]>), Error> {
        let count = self.deck_record(deck)?.gate.published;
        let Some(members) = self.decks.members.as_ref() else {
            return Ok((count, None));
        };
        if members.records.capacity() > N || count > N {
            return Err(Error::Capacity);
        }
        let mut snapshot = [None; N];
        let mut retained = 0;
        for position in 0..members.records.capacity() {
            if let Some((_, member)) = members.records.published_at(position)
                && member.deck == deck
            {
                snapshot[position] = Some(member.unit);
                retained += 1;
            }
        }
        if retained != count {
            return Err(Error::Busy);
        }
        Ok((count, Some(snapshot)))
    }

    /// All Units, including Ending and in-flight links, remain in the
    /// paid member directory until the original joint Ended commit.
    pub(crate) fn source_audience(
        &mut self,
        id: DeckId,
        qualification: &'static crate::basis::nest::Qualification,
        audience: crate::basis::cell::Audience,
    ) -> Result<crate::basis::cell::Audience, Error> {
        use crate::basis::cell::{Audience, UseRequest};
        self.deck_record(id)?;
        let qualification = qualification.id();
        let Some(allowed) = audience.selected_units(id, qualification) else {
            return Ok(Audience::admitted(id, qualification));
        };
        let count = self.deck_record(id)?.gate.published;
        if count != 0 {
            let members = self.decks.members.as_ref().ok_or(Error::Scope)?;
            if members.records.capacity() > UseRequest::MAX_RESERVATIONS {
                return Err(Error::Capacity);
            }
            let mut admitted = 0;
            for slot in 0..members.records.capacity() {
                if let Some((_, m)) = members.records.published_at(slot)
                    && m.deck == id
                {
                    if !allowed.contains(&m.unit) {
                        return Err(Error::Cell(crate::basis::cell::Error::Scope));
                    }
                    admitted += 1;
                }
            }
            if admitted != count {
                return Err(Error::Scope);
            }
        }
        Audience::units(id, qualification, allowed).map_err(Error::Cell)
    }
}

impl Nest {
    /// Inspect one prepaid link of the requested Deck generation.
    pub fn deck_member_at(&self, deck: DeckId, slot: usize) -> Result<Option<UnitId>, Error> {
        self.state.acquire(|state| {
            state.record(deck.nest())?;
            state.deck_record(deck)?;
            let members = state.decks.members.as_ref().ok_or(Error::Scope)?;
            if slot >= members.records.capacity() {
                return Err(Error::Scope);
            }
            Ok(members
                .records
                .published_at(slot)
                .and_then(|(_, member)| (member.deck == deck).then_some(member.unit)))
        })?
    }
}

impl State {
    pub(crate) fn prepare_execution(
        &mut self,
        binding: DeckLocator,
        unit: UnitId,
    ) -> Result<PreparedSeat, Error> {
        let record = self.record(binding.id())?;
        if record.phase != Phase::Living {
            return Err(Error::Shut);
        }
        let count = record
            .recoverable_refs
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        if self.deck_phase(binding.deck())? != Phase::Living {
            return Err(Error::Shut);
        }
        let position = self
            .decks
            .members
            .as_mut()
            .map(Members::reserve)
            .transpose()?;
        self.record_mut(binding.id())
            .expect("checked Nest")
            .recoverable_refs = count;
        self.deck_record(binding.deck())
            .expect("original Deck")
            .gate
            .prepare();
        Ok(PreparedSeat {
            binding,
            unit,
            position,
        })
    }

    /// The caller jointly rechecked native admission, views and the
    /// original Unit reservation. Make its exact member visible with the Unit.
    pub(crate) fn publish_execution(&mut self, prepared: PreparedSeat) -> Seat {
        let PreparedSeat {
            binding,
            unit,
            position,
        } = prepared;
        let deck = self.deck_record(binding.deck()).expect("prepared Deck");
        deck.gate.publish();
        let position = position.map(|reservation| {
            self.decks
                .members
                .as_mut()
                .expect("prepared member directory")
                .publish(reservation, binding.deck(), unit)
        });
        Seat { binding, position }
    }

    pub(crate) fn cancel_execution(&mut self, prepared: PreparedSeat) {
        let PreparedSeat {
            binding, position, ..
        } = prepared;
        if let Some(position) = position {
            self.decks
                .members
                .as_mut()
                .expect("prepared member directory")
                .cancel(position);
        }
        self.deck_record(binding.deck())
            .expect("prepared Deck")
            .gate
            .cancel();
        self.record_mut(binding.id())
            .expect("prepared Nest")
            .recoverable_refs -= 1;
    }

    pub(crate) fn release_execution(&mut self, reference: Seat, unit: UnitId) -> Result<(), Error> {
        let id = reference.deck();
        let position = reference.position;
        let count = self
            .record(id.nest())?
            .recoverable_refs
            .checked_sub(1)
            .ok_or(Error::State)?;
        if self.deck_unit_count(id)? == 0 {
            return Err(Error::State);
        }
        match (&mut self.decks.members, position) {
            (Some(members), Some(position)) => members.remove(position, id, unit)?,
            (None, None) => {}
            _ => return Err(Error::State),
        }
        self.deck_record(id).expect("original Deck").gate.consume();
        self.record_mut(id.nest())
            .expect("checked Nest")
            .recoverable_refs = count;
        Ok(())
    }
}

/// A non-cloneable execution-lifetime relation. Only Unit publication can
/// commit it; the original Ended commit explicitly consumes its count.
pub(crate) struct Seat {
    binding: DeckLocator,
    position: Option<Key<usize>>,
}

/// Owns a private member slot (if supplied) and one Nest/Deck retention.
/// The reservation stays outside the live member index until publication.
#[must_use]
pub(crate) struct PreparedSeat {
    binding: DeckLocator,
    unit: UnitId,
    position: Option<Reservation<usize>>,
}

impl Seat {
    pub(crate) fn deck(&self) -> DeckId {
        self.binding.deck()
    }

    pub(crate) fn binding(&self) -> DeckLocator {
        self.binding
    }
}
