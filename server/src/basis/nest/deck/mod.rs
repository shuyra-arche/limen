//! Logical Context identities, custody positions, relationships and retirement.

mod authority;
mod index;
mod record;
mod retirement;
use index::DeckIndex;
pub use index::DeckStorage;
use record::{DeckGate, DeckRecord};
pub(crate) mod link;
pub(in crate::basis) use authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub(crate) mod seat;
pub use authority::{DeckClose, DeckOperation, DeckPermit, DeckPublication, DeckRights};
pub use link::LinkStorage;
pub use seat::MemberStorage;
pub(crate) use seat::{PreparedSeat, Seat};

use super::{DeckId, Error, Nest, NestId, NestLocator, Phase, State};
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
    context: DeckId,
    slot: Slot,
}
impl CustodyPosition {
    pub(crate) fn new(context: DeckId, slot: Slot) -> Self {
        Self { context, slot }
    }
    pub fn context(self) -> DeckId {
        self.context
    }
}

pub(super) struct Decks {
    index: DeckIndex,
    associations: link::Links,
    members: Option<seat::Members>,
}

impl Decks {
    pub(super) fn new<const C: usize, const A: usize>(
        contexts: &'static mut DeckStorage<C>,
        associations: &'static mut LinkStorage<A>,
    ) -> Result<Self, Error> {
        Ok(Self {
            index: DeckIndex::new(contexts)?,
            associations: link::Links::new(associations)?,
            members: None,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
}

impl super::NestLocator {
    pub(crate) fn has_deck_units(self, id: DeckId) -> Result<bool, Error> {
        self.state().acquire(|state| state.deck_has_units(id))?
    }
}

impl super::State {
    fn deck_record(&mut self, id: DeckId) -> Result<&mut DeckRecord, Error> {
        self.record(id.nest())?;
        let key = self.contexts.index.key(id);
        self.contexts.index.records.get_mut(key).ok_or(Error::Gone)
    }
    pub(crate) fn custody_position(
        &mut self,
        id: DeckId,
    ) -> Result<Option<CustodyPosition>, Error> {
        Ok(self
            .deck_record(id)?
            .custody
            .map(|slot| CustodyPosition::new(id, slot)))
    }
    pub(crate) fn prepare_context(&mut self, nest: NestId) -> Result<DeckId, Error> {
        if self.record(nest)?.phase != Phase::Living {
            return Err(Error::Shut);
        }
        self.contexts.index.next_id(nest)
    }
    pub(crate) fn publish_context(&mut self, id: DeckId, slot: Slot) {
        self.contexts.index.publish(id, Some(slot));
    }
    pub(crate) fn check_custody(&mut self, id: DeckId, slot: Slot) -> Result<(), Error> {
        if self.deck_record(id)?.custody != Some(slot) {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub(crate) fn deck_has_units(&mut self, id: DeckId) -> Result<bool, Error> {
        Ok(self.deck_unit_count(id)? != 0)
    }

    pub(crate) fn deck_phase(&mut self, id: DeckId) -> Result<Phase, Error> {
        Ok(self.deck_record(id)?.gate.phase())
    }
    pub(crate) fn deck_unit_count(&mut self, id: DeckId) -> Result<usize, Error> {
        Ok(self.deck_record(id)?.gate.published)
    }
    pub(crate) fn view_count(&mut self, id: DeckId) -> Result<usize, Error> {
        Ok(self.deck_record(id)?.projections)
    }
    pub(crate) fn deck_view(&mut self, id: DeckId) -> Result<Option<super::ViewId>, Error> {
        Ok(self.deck_record(id)?.projection_head)
    }
    pub(super) fn link_deck_view(&mut self, id: super::ViewId) -> Option<super::ViewId> {
        let context = self.deck_record(id.context()).expect("retained Context");
        context.projections += 1;
        context.projection_head.replace(id)
    }

    pub(super) fn unlink_deck_view(&mut self, id: super::ViewId, next: Option<super::ViewId>) {
        let context = self.deck_record(id.context()).expect("retained Context");
        if context.projection_head == Some(id) {
            context.projection_head = next;
        }
        context.projections -= 1;
    }

    // The candidate may belong to a not-yet-published Nest. Publication
    // is performed in the original joint construction commit.
    pub(crate) fn next_deck(&self, nest: NestId) -> Result<DeckId, Error> {
        self.contexts.index.next_id(nest)
    }

    pub(super) fn publish_empty_deck(&mut self, id: DeckId) {
        self.contexts.index.publish_empty(id);
    }
}
impl Nest {
    /// Return the head of this Context’s retained Projection list.
    pub fn deck_view(&self, id: DeckId) -> Result<Option<super::ViewId>, Error> {
        self.next_deck_view(id, None)
    }

    /// Follow one retained Projection in this Context. Restart at the head if
    /// the exact cursor has retired.
    pub fn next_deck_view(
        &self,
        id: DeckId,
        after: Option<super::ViewId>,
    ) -> Result<Option<super::ViewId>, Error> {
        self.state.acquire(|state| {
            let head = state.deck_view(id)?;
            let Some(cursor) = after else { return Ok(head) };
            if cursor.context() != id {
                return Err(Error::Scope);
            }
            state.next_deck_view_link(cursor)
        })?
    }

    /// Observe the exact logical Context and its opaque custody position.
    pub fn observe_deck(&self, id: DeckId) -> Result<DeckObservation, Error> {
        self.state
            .acquire(|state| Ok(state.deck_record(id)?.observation(id)))?
    }

    pub(crate) fn observe_rootless_deck(&self, id: DeckId) -> Result<Phase, Error> {
        self.state.acquire(|state| {
            let record = state.deck_record(id)?;
            if record.custody.is_some() {
                return Err(Error::Scope);
            }
            Ok(record.gate.phase())
        })?
    }
}

/// Copyable locator for one generational Context in its original Nest.
/// Actual execution requires a live association and an admitted Unit.
#[derive(Clone, Copy)]
pub(crate) struct DeckLocator {
    pub(super) nest: NestLocator,
    position: Key<()>,
}

impl DeckLocator {
    /// Only a candidate until the original Bind grant, Unit and Nest are
    /// checked jointly. A caller-supplied identity alone does not admit a Unit.
    pub(crate) fn candidate(nest: &'static Nest, context: DeckId) -> Self {
        Self {
            nest: NestLocator::new(nest, context.nest()),
            position: context.directory_position(),
        }
    }

    pub(crate) fn id(self) -> NestId {
        self.nest.id()
    }

    pub(crate) fn context(self) -> DeckId {
        DeckId::at(self.nest.id(), self.position)
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        self.nest.state()
    }

    pub(crate) fn owner(self) -> &'static Nest {
        self.nest.slot
    }

    pub(crate) fn locator(self) -> NestLocator {
        self.nest
    }
    pub(crate) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.record(self.id())?.phase != Phase::Living
            || state.deck_phase(self.context())? != Phase::Living
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
    /// Existing v2 execution may continue within its original open Context.
    /// General domains gain no new entry after their parent closes.
    pub(crate) fn check_continuation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.deck_phase(self.context())? != Phase::Living {
            return Err(Error::Shut);
        }
        let parent = state.record(self.id())?;
        if parent.phase == Phase::Living
            || (parent.phase == Phase::Closing && parent.domain.is_none())
        {
            Ok(())
        } else {
            Err(Error::Shut)
        }
    }

    pub(crate) fn check_retained(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.record(self.id())?.phase == Phase::Draining
            || state.deck_phase(self.context())? == Phase::Draining
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/deck_gate.rs"]
mod deck_gate_tests;
