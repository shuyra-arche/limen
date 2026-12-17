//! Logical Deck identities, custody positions, relationships and retirement.

mod authority;
mod gate;
mod index;
mod retirement;
use gate::DeckGate;
pub use index::DeckStorage;
pub(crate) mod link;
pub(in crate::basis) use authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub(crate) mod seat;
pub use authority::{DeckClose, DeckOperation, DeckPermit, DeckPublication, DeckRights};
pub use link::LinkStorage;
pub use seat::MemberStorage;
pub(crate) use seat::{PreparedSeat, Seat};

use super::{DeckId, Error, NestId, NestLocator, NestStorage, Phase, State};
use crate::utils::identity::treaty::{GenerationTable, Key, Slot};
use crate::utils::index::list::Members;
use crate::utils::index::slots::Slots;
use crate::utils::sync::treaty::{TurnAccess, TurnLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeckObservation {
    pub custody: Option<CustodyPosition>,
    pub phase: Phase,
}

/// Names one exact provider position; equal local slots in distinct Decks
/// are unrelated. This locator never supplies native authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustodyPosition {
    deck: DeckId,
    pub(super) slot: Slot,
}
impl CustodyPosition {
    pub(crate) fn new(deck: DeckId, slot: Slot) -> Self {
        Self { deck, slot }
    }
    pub fn deck(self) -> DeckId {
        self.deck
    }
}

pub(super) struct Decks {
    records: GenerationTable<'static, (), Deck>,
    live: usize,
    cursor: usize,
    links: Slots<link::Link>,
    members: Option<seat::Members>,
}

impl Decks {
    pub(super) fn new<const C: usize, const A: usize>(
        decks: &'static mut DeckStorage<C>,
        links: &'static mut LinkStorage<A>,
    ) -> Result<Self, Error> {
        if A != 0 && Slot::new(A - 1).is_none() {
            return Err(Error::Capacity);
        }
        Ok(Self {
            records: GenerationTable::new((), &mut decks.records).map_err(|_| Error::Capacity)?,
            live: 0,
            cursor: 0,
            links: Slots::new(&mut links.0),
            members: None,
        })
    }

    pub(super) fn position(&self, slot: Slot) -> Key<()> {
        self.records
            .published_at(slot.index())
            .expect("retained Deck")
            .0
    }

    pub(super) fn is_empty(&self) -> bool {
        self.live == 0
    }
}

impl super::NestLocator<'static> {
    pub(crate) fn has_deck_units(self, id: DeckId) -> Result<bool, Error> {
        self.state()
            .acquire(|state| Ok(state.deck(id)?.has_units()))?
    }
}

pub(crate) struct Deck {
    custody: Option<Slot>,
    gate: DeckGate,
    links: Members<Slot>,
    pub(super) views: Members<Slot>,
}

impl Deck {
    fn check_edges_settled(&self) -> Result<(), Error> {
        if self.views.len() != 0 || self.links.len() != 0 {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

impl Deck {
    pub(super) fn observation(&self, id: DeckId) -> DeckObservation {
        DeckObservation {
            custody: self.custody.map(|slot| CustodyPosition::new(id, slot)),
            phase: self.gate.phase(),
        }
    }
}

impl Deck {
    pub(crate) fn phase(&self) -> Phase {
        self.gate.phase()
    }
    pub(crate) fn has_units(&self) -> bool {
        self.gate.published != 0
    }
    pub(crate) fn view_count(&self) -> usize {
        self.views.len()
    }
    pub(crate) fn link_count(&self) -> usize {
        self.links.len()
    }
    pub(crate) fn check_custody(&self, slot: Slot) -> Result<(), Error> {
        if self.custody != Some(slot) {
            return Err(Error::Scope);
        }
        Ok(())
    }
}
impl super::State {
    pub(crate) fn deck_view_head(&self, id: DeckId) -> Result<Option<super::ViewId>, Error> {
        Ok(self.follow_view(self.deck(id)?.views.head()))
    }

    pub(crate) fn deck(&self, id: DeckId) -> Result<&Deck, Error> {
        self.nest(id.nest())?;
        self.decks
            .records
            .get(id.directory_position())
            .ok_or(Error::Gone)
    }

    pub(super) fn deck_mut(&mut self, id: DeckId) -> Result<&mut Deck, Error> {
        self.nest(id.nest())?;
        self.decks
            .records
            .get_mut(id.directory_position())
            .ok_or(Error::Gone)
    }
    pub(crate) fn custody_position(&self, id: DeckId) -> Result<Option<CustodyPosition>, Error> {
        Ok(self
            .deck(id)?
            .custody
            .map(|slot| CustodyPosition::new(id, slot)))
    }
    pub(crate) fn prepare_deck(&mut self, nest: NestId) -> Result<DeckId, Error> {
        if self.nest(nest)?.phase != Phase::Living {
            return Err(Error::Shut);
        }
        self.decks.next_id(nest)
    }
    pub(crate) fn publish_deck(&mut self, id: DeckId, slot: Slot) {
        self.decks.publish(id, Some(slot));
    }
    // The candidate may belong to a not-yet-published Nest. Publication
    // is performed in the original joint construction commit.
    pub(crate) fn next_deck(&self, nest: NestId) -> Result<DeckId, Error> {
        self.decks.next_id(nest)
    }

    pub(super) fn publish_empty_deck(&mut self, id: DeckId) {
        self.decks.publish(id, None);
    }
}
impl NestStorage {
    /// Return the head of this Deck’s retained View list.
    pub fn deck_view(&self, id: DeckId) -> Result<Option<super::ViewId>, Error> {
        self.next_deck_view(id, None)
    }

    /// Follow one retained View in this Deck. Restart at the head if
    /// the exact cursor has retired.
    pub fn next_deck_view(
        &self,
        id: DeckId,
        after: Option<super::ViewId>,
    ) -> Result<Option<super::ViewId>, Error> {
        self.state.acquire(|state| {
            let deck = state.deck(id)?;
            let Some(cursor) = after else {
                return Ok(state.follow_view(deck.views.head()));
            };
            if cursor.deck() != id {
                return Err(Error::Scope);
            }
            state.next_deck_view_link(cursor)
        })?
    }

    /// Observe the exact logical Deck and its opaque custody position.
    pub fn observe_deck(&self, id: DeckId) -> Result<DeckObservation, Error> {
        self.state
            .acquire(|state| Ok(state.deck(id)?.observation(id)))?
    }

    pub(crate) fn observe_rootless_deck(&self, id: DeckId) -> Result<Phase, Error> {
        self.state.acquire(|state| {
            let record = state.deck(id)?;
            if record.custody.is_some() {
                return Err(Error::Scope);
            }
            Ok(record.gate.phase())
        })?
    }
}

/// Copyable locator for one generational Deck in its original Nest.
/// Actual execution requires a live link and an admitted Unit.
#[derive(Clone, Copy)]
pub(crate) struct DeckLocator {
    pub(super) nest: NestLocator<'static>,
    position: Key<()>,
}

impl DeckLocator {
    /// Only a candidate until the original Bind grant, Unit and Nest are
    /// checked jointly. A caller-supplied identity alone does not admit a Unit.
    pub(crate) fn candidate(nest: &'static NestStorage, deck: DeckId) -> Self {
        Self {
            nest: NestLocator::new(nest, deck.nest()),
            position: deck.directory_position(),
        }
    }

    pub(crate) fn id(self) -> NestId {
        self.nest.id()
    }

    pub(crate) fn deck(self) -> DeckId {
        DeckId::at(self.nest.id(), self.position)
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        self.nest.state()
    }

    pub(crate) fn owner(self) -> &'static NestStorage {
        self.nest.slot
    }

    pub(crate) fn locator(self) -> NestLocator<'static> {
        self.nest
    }
    pub(crate) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.nest(self.id())?.phase != Phase::Living
            || state.deck(self.deck())?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
    /// Existing v2 execution may continue within its original open Deck.
    /// General domains gain no new entry after their parent closes.
    pub(crate) fn check_continuation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.deck(self.deck())?.phase() != Phase::Living {
            return Err(Error::Shut);
        }
        let parent = state.nest(self.id())?;
        if parent.allows_continuation() {
            Ok(())
        } else {
            Err(Error::Shut)
        }
    }

    pub(crate) fn check_retained(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.nest(self.id())?.phase == Phase::Draining
            || state.deck(self.deck())?.phase() == Phase::Draining
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/deck_gate.rs"]
mod deck_gate_tests;
