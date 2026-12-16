//! Logical Deck identities, custody positions, relationships and retirement.

mod authority;
mod gate;
mod index;
mod retirement;
use gate::DeckGate;
use index::DeckIndex;
pub use index::DeckStorage;
pub(crate) mod link;
pub(in crate::basis) use authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub(crate) mod seat;
pub use authority::{DeckClose, DeckOperation, DeckPermit, DeckPublication, DeckRights};
pub use link::LinkStorage;
pub use seat::MemberStorage;
pub(crate) use seat::{PreparedSeat, Seat};

use super::{DeckId, Error, NestId, NestLocator, NestStorage, Phase, State};
use crate::utils::identity::treaty::{Key, Slot};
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
    index: DeckIndex,
    links: link::Links,
    members: Option<seat::Members>,
}

impl Decks {
    pub(super) fn new<const C: usize, const A: usize>(
        decks: &'static mut DeckStorage<C>,
        links: &'static mut LinkStorage<A>,
    ) -> Result<Self, Error> {
        Ok(Self {
            index: DeckIndex::new(decks)?,
            links: link::Links::new(links)?,
            members: None,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.index.is_empty()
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
    links: usize,
    link_head: Option<Slot>,
    views: usize,
    view_head: Option<crate::basis::nest::ViewId>,
}

impl Deck {
    fn check_edges_settled(&self) -> Result<(), Error> {
        if self.views != 0
            || self.view_head.is_some()
            || self.links != 0
            || self.link_head.is_some()
        {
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
        self.views
    }
    pub(crate) fn view_head(&self) -> Option<super::ViewId> {
        self.view_head
    }
    pub(crate) fn link_count(&self) -> usize {
        self.links
    }
    pub(crate) fn check_custody(&self, slot: Slot) -> Result<(), Error> {
        if self.custody != Some(slot) {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub(super) fn link_view(&mut self, id: super::ViewId) -> Option<super::ViewId> {
        self.views += 1;
        self.view_head.replace(id)
    }
    pub(super) fn unlink_view(&mut self, id: super::ViewId, next: Option<super::ViewId>) {
        if self.view_head == Some(id) {
            self.view_head = next;
        }
        self.views -= 1;
    }
}
impl super::State {
    pub(crate) fn deck(&self, id: DeckId) -> Result<&Deck, Error> {
        self.nest(id.nest())?;
        let key = self.decks.index.key(id);
        self.decks.index.records.get(key).ok_or(Error::Gone)
    }

    pub(super) fn deck_mut(&mut self, id: DeckId) -> Result<&mut Deck, Error> {
        self.nest(id.nest())?;
        let key = self.decks.index.key(id);
        self.decks.index.records.get_mut(key).ok_or(Error::Gone)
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
        self.decks.index.next_id(nest)
    }
    pub(crate) fn publish_deck(&mut self, id: DeckId, slot: Slot) {
        self.decks.index.publish(id, Some(slot));
    }
    // The candidate may belong to a not-yet-published Nest. Publication
    // is performed in the original joint construction commit.
    pub(crate) fn next_deck(&self, nest: NestId) -> Result<DeckId, Error> {
        self.decks.index.next_id(nest)
    }

    pub(super) fn publish_empty_deck(&mut self, id: DeckId) {
        self.decks.index.publish_empty(id);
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
            let head = state.deck(id)?.view_head();
            let Some(cursor) = after else { return Ok(head) };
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
