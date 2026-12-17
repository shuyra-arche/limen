//! Prepaid discovery of the exact Unit generations admitted to one Deck.

use super::super::Phase;
use super::{DeckId, DeckLocator, NestStorage};
use crate::{
    basis::{nest::Error, unit::UnitId},
    utils::identity::treaty::{
        GenerationTable, Key, Reservation, ReserveError, Slot, TableStorage,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Member {
    // The published Seat keeps this exact Deck until Unit Ended.
    deck: Slot,
    unit: UnitId,
}

/// One record per simultaneous Unit link. Records are retired by the
/// original Unit publication rollback or Ended commit.
pub type MemberStorage<const N: usize> = TableStorage<Member, N>;

type Members = GenerationTable<'static, (), Member>;

/// Every prepared or published Seat retains this Nest. With a supplied
/// directory the original reservation already owns that contribution.
pub(super) enum Seats {
    Counted(usize),
    Tracked(Members),
}

impl Seats {
    fn members(&self) -> Option<&Members> {
        match self {
            Self::Counted(_) => None,
            Self::Tracked(members) => Some(members),
        }
    }

    fn reserve(&mut self) -> Result<Option<Reservation<()>>, Error> {
        match self {
            Self::Counted(count) => {
                *count = count.checked_add(1).ok_or(Error::Exhausted)?;
                Ok(None)
            }
            Self::Tracked(members) => members.reserve().map(Some).map_err(|error| match error {
                ReserveError::IdentityExhausted => Error::Exhausted,
                _ => Error::Capacity,
            }),
        }
    }

    fn publish(
        &mut self,
        position: Option<Reservation<()>>,
        deck: DeckId,
        unit: UnitId,
    ) -> Option<Key<()>> {
        match (self, position) {
            (Self::Counted(_), None) => None,
            (Self::Tracked(members), Some(reservation)) => {
                let member = Member {
                    deck: deck.directory_position().slot(),
                    unit,
                };
                Some(
                    members
                        .publish(reservation, member)
                        .expect("reserved member"),
                )
            }
            _ => unreachable!("original Seat profile"),
        }
    }

    fn cancel(&mut self, position: Option<Reservation<()>>) {
        match (self, position) {
            (Self::Counted(count), None) => *count = count.checked_sub(1).expect("prepared Seat"),
            (Self::Tracked(members), Some(reservation)) => {
                let duty = members
                    .cancel(reservation)
                    .expect("original private member");
                members.release(duty).expect("cancelled member");
            }
            _ => unreachable!("original Seat profile"),
        }
    }

    fn release(
        &mut self,
        position: Option<Key<()>>,
        deck: DeckId,
        unit: UnitId,
    ) -> Result<(), Error> {
        match (self, position) {
            (Self::Counted(count), None) => *count = count.checked_sub(1).ok_or(Error::State)?,
            (Self::Tracked(members), Some(key)) => {
                let member = Member {
                    deck: deck.directory_position().slot(),
                    unit,
                };
                if members.get(key) != Some(&member) {
                    return Err(Error::Gone);
                }
                members.remove_settled(key).expect("completed member");
            }
            _ => return Err(Error::State),
        }
        Ok(())
    }
}

impl super::Decks {
    pub(in crate::basis::nest) fn seat_count(&self) -> usize {
        match &self.seats {
            Seats::Counted(count) => *count,
            Seats::Tracked(members) => members.occupied(),
        }
    }
}

impl NestStorage {
    /// Supply a membership directory before the Nest is first published.
    /// Ordinary trusted Nest construction can still use the counted profile.
    pub fn track_members<const N: usize>(
        &mut self,
        storage: &'static mut MemberStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let state = self.state.get_mut();
        if state.entry.generation.is_some() || !matches!(state.decks.seats, Seats::Counted(0)) {
            return Err(Error::State);
        }
        state.decks.seats = Seats::Tracked(storage.table(()).map_err(|_| Error::Capacity)?);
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
        let count = self.deck(deck)?.published;
        let Some(members) = self.decks.seats.members() else {
            return Ok((count, None));
        };
        if members.capacity() > N || count > N {
            return Err(Error::Capacity);
        }
        let mut snapshot = [None; N];
        let mut retained = 0;
        for position in 0..members.capacity() {
            if let Some((_, member)) = members.published_at(position)
                && member.deck == deck.directory_position().slot()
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
        self.deck(id)?;
        let qualification = qualification.id();
        let Some(allowed) = audience.selected_units(id, qualification) else {
            return Ok(Audience::admitted(id, qualification));
        };
        let count = self.deck(id)?.published;
        if count != 0 {
            let members = self.decks.seats.members().ok_or(Error::Scope)?;
            if members.capacity() > UseRequest::MAX_RESERVATIONS {
                return Err(Error::Capacity);
            }
            let mut admitted = 0;
            for slot in 0..members.capacity() {
                if let Some((_, m)) = members.published_at(slot)
                    && m.deck == id.directory_position().slot()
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

impl NestStorage {
    /// Inspect one prepaid link of the requested Deck generation.
    pub fn deck_member_at(&self, deck: DeckId, slot: usize) -> Result<Option<UnitId>, Error> {
        self.state.acquire(|state| {
            state.nest(deck.nest())?;
            state.deck(deck)?;
            let members = state.decks.seats.members().ok_or(Error::Scope)?;
            if slot >= members.capacity() {
                return Err(Error::Scope);
            }
            Ok(members.published_at(slot).and_then(|(_, member)| {
                (member.deck == deck.directory_position().slot()).then_some(member.unit)
            }))
        })?
    }
}

use crate::utils::sync::treaty::TurnAccess;
impl DeckLocator {
    pub(crate) fn prepare_seat(
        self,
        held: &mut TurnAccess<'_>,
        unit: UnitId,
    ) -> Result<PreparedSeat, Error> {
        let state = held.access(self.state()).expect("original Nest");
        if state.nest(self.id())?.phase != Phase::Living {
            return Err(Error::Shut);
        }
        let deck = state
            .decks
            .records
            .get_mut(self.deck().directory_position())
            .ok_or(Error::Gone)?;
        if deck.phase() != Phase::Living {
            return Err(Error::Shut);
        }
        let position = state.decks.seats.reserve()?;
        // This Deck's total is bounded by the successful Nest reservation.
        deck.prepared += 1;
        Ok(PreparedSeat {
            binding: self,
            unit,
            position,
        })
    }
}
impl super::Deck {
    fn end_preparation(&mut self) {
        self.prepared = self
            .prepared
            .checked_sub(1)
            .expect("original prepared Seat");
    }
}

impl PreparedSeat {
    /// Publish only in the joint Unit commit after rechecking native admission.
    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> Seat {
        let Self {
            binding,
            unit,
            position,
        } = self;
        let state = held.access(binding.state()).expect("original Nest");
        let deck = state.deck_mut(binding.deck()).expect("prepared Deck");
        assert_eq!(deck.phase, Phase::Living, "original Seat admission");
        deck.end_preparation();
        deck.published += 1;
        let position = state.decks.seats.publish(position, binding.deck(), unit);
        Seat { binding, position }
    }
    pub(crate) fn cancel(self, held: &mut TurnAccess<'_>) {
        let Self {
            binding, position, ..
        } = self;
        let state = held.access(binding.state()).expect("original Nest");
        state
            .deck_mut(binding.deck())
            .expect("prepared Deck")
            .end_preparation();
        state.decks.seats.cancel(position);
    }
}
impl Seat {
    pub(crate) fn release(self, held: &mut TurnAccess<'_>, unit: UnitId) -> Result<(), Error> {
        let state = held.access(self.binding.state()).expect("original Nest");
        let id = self.deck();
        state.nest(id.nest())?;
        let deck = state
            .decks
            .records
            .get_mut(id.directory_position())
            .ok_or(Error::Gone)?;
        if !deck.has_units() {
            return Err(Error::State);
        }
        state.decks.seats.release(self.position, id, unit)?;
        deck.published -= 1;
        Ok(())
    }
}

/// A non-cloneable execution-lifetime relation. Only Unit publication can
/// commit it; the original Ended commit explicitly consumes its count.
pub(crate) struct Seat {
    binding: DeckLocator,
    position: Option<Key<()>>,
}

/// Owns a private member slot (if supplied) and one Nest/Deck retention.
/// The reservation stays outside the live member index until publication.
#[must_use]
pub(crate) struct PreparedSeat {
    binding: DeckLocator,
    unit: UnitId,
    position: Option<Reservation<()>>,
}

impl Seat {
    pub(crate) fn deck(&self) -> DeckId {
        self.binding.deck()
    }

    pub(crate) fn binding(&self) -> DeckLocator {
        self.binding
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/seat.rs"]
mod tests;
