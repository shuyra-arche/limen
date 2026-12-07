//! Logical Context identities, custody positions, relationships and retirement.

mod authority;
pub(crate) mod link;
pub(in crate::basis) use authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub(crate) mod seat;
pub use authority::{DeckClose, DeckOperation, DeckPermit, DeckPublication, DeckRights};
pub use link::LinkStorage;
pub use seat::MemberStorage;
pub(crate) use seat::{PreparedSeat, Seat};

use super::{DeckId, Error, Nest, NestId, NestLocator, Phase, State};
use crate::metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot};
use crate::metal::sync::treaty::{TurnAccess, TurnLock};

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeckLifecycle {
    Living,
    Closing,
    Draining,
}

struct DeckGate {
    lifecycle: DeckLifecycle,
    // These are different responsibilities. A rollback only clears a
    // preparation; Unit Ended clears the published Seat.
    prepared: usize,
    published: usize,
}

impl DeckGate {
    const fn new() -> Self {
        Self {
            lifecycle: DeckLifecycle::Living,
            prepared: 0,
            published: 0,
        }
    }

    fn phase(&self) -> Phase {
        match self.lifecycle {
            DeckLifecycle::Living => Phase::Living,
            DeckLifecycle::Closing => Phase::Closing,
            DeckLifecycle::Draining => Phase::Draining,
        }
    }

    fn close(&mut self) {
        if self.lifecycle == DeckLifecycle::Living {
            self.lifecycle = DeckLifecycle::Closing;
        }
    }

    fn begin_drain(&mut self) -> Result<Phase, Error> {
        match self.lifecycle {
            DeckLifecycle::Living => Err(Error::State),
            DeckLifecycle::Closing if self.prepared != 0 || self.published != 0 => {
                Ok(Phase::Closing)
            }
            DeckLifecycle::Closing | DeckLifecycle::Draining => {
                debug_assert_eq!((self.prepared, self.published), (0, 0));
                self.lifecycle = DeckLifecycle::Draining;
                Ok(Phase::Draining)
            }
        }
    }

    fn check_draining(&self) -> Result<(), Error> {
        match self.lifecycle {
            DeckLifecycle::Living => Err(Error::State),
            DeckLifecycle::Closing => Err(Error::Busy),
            DeckLifecycle::Draining => Ok(()),
        }
    }

    fn prepare(&mut self) {
        assert_eq!(self.lifecycle, DeckLifecycle::Living, "new Seat admission");
        self.prepared += 1;
    }

    fn publish(&mut self) {
        assert_eq!(
            self.lifecycle,
            DeckLifecycle::Living,
            "original Seat admission"
        );
        self.cancel();
        self.published += 1;
    }

    fn cancel(&mut self) {
        self.prepared = self
            .prepared
            .checked_sub(1)
            .expect("original prepared Seat");
    }

    fn consume(&mut self) {
        self.published = self
            .published
            .checked_sub(1)
            .expect("original published Seat");
    }
}

struct DeckRecord {
    custody: Option<Slot>,
    gate: DeckGate,
    associations: usize,
    association_head: Option<Slot>,
    projections: usize,
    projection_head: Option<super::ViewId>,
}

impl DeckRecord {
    fn check_edges_settled(&self) -> Result<(), Error> {
        if self.projections != 0
            || self.projection_head.is_some()
            || self.associations != 0
            || self.association_head.is_some()
        {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

pub struct DeckStorage<const N: usize> {
    records: [Entry<DeckRecord>; N],
}
impl<const N: usize> DeckStorage<N> {
    pub const fn new() -> Self {
        Self {
            records: [const { Entry::EMPTY }; N],
        }
    }
}
impl<const N: usize> Default for DeckStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl DeckRecord {
    fn observation(&self, id: DeckId) -> DeckObservation {
        DeckObservation {
            custody: self.custody.map(|slot| CustodyPosition::new(id, slot)),
            phase: self.gate.phase(),
        }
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

struct DeckIndex {
    scope: usize,
    records: GenerationTable<'static, usize, DeckRecord>,
    live: usize,
    cursor: usize,
}
impl DeckIndex {
    pub(crate) fn new<const N: usize>(storage: &'static mut DeckStorage<N>) -> Result<Self, Error> {
        let scope = core::ptr::from_ref(storage).addr();
        Ok(Self {
            scope,
            records: GenerationTable::new(scope, &mut storage.records)
                .map_err(|_| Error::Capacity)?,
            live: 0,
            cursor: 0,
        })
    }
    pub(crate) fn next_id(&self, nest: NestId) -> Result<DeckId, Error> {
        let key = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(DeckId::at(nest, Key::new((), key.slot(), key.generation())))
    }
    fn publish(&mut self, id: DeckId, custody: Option<Slot>) {
        let key = self.key(id);
        let reservation = self.records.reserve().expect("preflighted Context");
        assert_eq!(reservation.key(), key);
        assert!(
            self.records
                .publish(
                    reservation,
                    DeckRecord {
                        custody,
                        gate: DeckGate::new(),
                        associations: 0,
                        association_head: None,
                        projections: 0,
                        projection_head: None,
                    }
                )
                .is_ok()
        );
        self.live += 1;
    }
    pub(crate) fn publish_empty(&mut self, id: DeckId) {
        self.publish(id, None);
    }
    fn settle(&mut self, key: Key<usize>) {
        self.records
            .detach(key)
            .expect("original withdrawn Context");
        let (done, _) = self.records.reclaim(key).expect("detached Context");
        self.records.release(done).expect("original Context slot");
        self.live -= 1;
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.live == 0
    }
    fn key(&self, id: DeckId) -> Key<usize> {
        let key = id.directory_position();
        Key::new(self.scope, key.slot(), key.generation())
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
    pub(crate) fn begin_deck_retirement(&mut self, id: DeckId) -> Result<Phase, Error> {
        self.deck_record(id)?.gate.begin_drain()
    }

    /// Only the actual owner, after native return, can settle this custody.
    /// Consume the Deck and its exact custody together; a rejection leaves
    /// both in place. The original links and Views must already be settled.
    pub(crate) fn finish_deck_custody(&mut self, id: DeckId, slot: Slot) -> Result<(), Error> {
        self.check_custody(id, slot)?;
        self.settle_deck(id, Some(slot))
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
    pub(crate) fn close_deck(&mut self, id: DeckId) -> Result<(), Error> {
        self.close_deck_links(id)?;
        self.deck_record(id)?.gate.close();
        Ok(())
    }

    fn settle_deck(&mut self, id: DeckId, custody: Option<Slot>) -> Result<(), Error> {
        // The provider settles its own exclusions before returning custody.
        // A requester's independent exclusion may retain this generation's
        // range after the External tree and Deck themselves have returned.
        let record = self.deck_record(id)?;
        record.gate.check_draining()?;
        record.check_edges_settled()?;
        if record.custody != custody {
            return Err(Error::Busy);
        }
        self.contexts.index.settle(self.contexts.index.key(id));
        Ok(())
    }

    pub(crate) fn settle_rootless_deck(&mut self, id: DeckId) -> Result<(), Error> {
        let record = self.deck_record(id)?;
        if record.custody.is_some() {
            return Err(Error::Busy);
        }
        // No provider may be awaited for a logical-only Deck, but its
        // original Seats and other retained edges still have to settle.
        if record.gate.begin_drain()? != Phase::Draining {
            return Err(Error::Busy);
        }
        self.settle_deck(id, None)
    }
    /// Inspect one logical position; actual owners independently finish native work.
    pub(crate) fn drain_rootless_deck(&mut self, nest: NestId) -> Result<bool, Error> {
        let index = &mut self.contexts.index;
        if index.live == 0 {
            return Ok(false);
        }
        let cursor = index.cursor;
        index.cursor = (cursor + 1) % index.records.capacity();
        if let Some((key, _)) = index.records.published_at(cursor) {
            let id = DeckId::at(nest, Key::new((), key.slot(), key.generation()));
            self.close_deck(id)?;
            match self.settle_rootless_deck(id) {
                Ok(()) | Err(Error::Busy) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(true)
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
    pub fn close_deck(&self, id: DeckId) -> Result<(), Error> {
        self.state.acquire(|state| state.close_deck(id))?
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
