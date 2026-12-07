//! Logical Context identities, custody positions, relationships and retirement.

pub(crate) mod association;
mod authority;
pub(in crate::basis) use authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub(crate) mod members;
pub use association::AssociationStorage;
pub use authority::{
    ContextClose, ContextOperation, ContextPermit, ContextPublication, ContextRights,
};
pub use members::MemberStorage;
pub(crate) use members::{ExecutionRef, PreparedExecution};

use super::{ContextId, Error, Nest, NestId, NestLocator, Phase, State};
use crate::metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot};
use crate::metal::sync::treaty::{TurnAccess, TurnLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextObservation {
    pub custody: Option<CustodyPosition>,
    pub phase: Phase,
}

/// Names one exact provider position; equal local slots in distinct Contexts
/// are unrelated. This locator never supplies native authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustodyPosition {
    context: ContextId,
    slot: Slot,
}
impl CustodyPosition {
    pub(crate) fn new(context: ContextId, slot: Slot) -> Self {
        Self { context, slot }
    }
    pub fn context(self) -> ContextId {
        self.context
    }
}

struct ContextRecord {
    custody: Option<Slot>,
    phase: Phase,
    associations: usize,
    association_head: Option<Slot>,
    units: usize,
    preparing_units: usize,
    projections: usize,
    projection_head: Option<super::ProjectionId>,
}

pub struct ContextStorage<const N: usize> {
    records: [Entry<ContextRecord>; N],
}
impl<const N: usize> ContextStorage<N> {
    pub const fn new() -> Self {
        Self {
            records: [const { Entry::EMPTY }; N],
        }
    }
}
impl<const N: usize> Default for ContextStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextRecord {
    fn observation(&self, id: ContextId) -> ContextObservation {
        ContextObservation {
            custody: self.custody.map(|slot| CustodyPosition::new(id, slot)),
            phase: self.phase,
        }
    }
}

pub(super) struct Contexts {
    index: ContextIndex,
    associations: association::Associations,
    members: Option<members::Members>,
}

impl Contexts {
    pub(super) fn new<const C: usize, const A: usize>(
        contexts: &'static mut ContextStorage<C>,
        associations: &'static mut AssociationStorage<A>,
    ) -> Result<Self, Error> {
        Ok(Self {
            index: ContextIndex::new(contexts)?,
            associations: association::Associations::new(associations)?,
            members: None,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
}

struct ContextIndex {
    scope: usize,
    records: GenerationTable<'static, usize, ContextRecord>,
    live: usize,
    cursor: usize,
}
impl ContextIndex {
    pub(crate) fn new<const N: usize>(
        storage: &'static mut ContextStorage<N>,
    ) -> Result<Self, Error> {
        let scope = core::ptr::from_ref(storage).addr();
        Ok(Self {
            scope,
            records: GenerationTable::new(scope, &mut storage.records)
                .map_err(|_| Error::Capacity)?,
            live: 0,
            cursor: 0,
        })
    }
    pub(crate) fn next_id(&self, nest: NestId) -> Result<ContextId, Error> {
        let key = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(ContextId::at(
            nest,
            Key::new((), key.slot(), key.generation()),
        ))
    }
    fn publish(&mut self, id: ContextId, custody: Option<Slot>) {
        let key = self.key(id);
        let reservation = self.records.reserve().expect("preflighted Context");
        assert_eq!(reservation.key(), key);
        assert!(
            self.records
                .publish(
                    reservation,
                    ContextRecord {
                        custody,
                        phase: Phase::Open,
                        associations: 0,
                        association_head: None,
                        units: 0,
                        preparing_units: 0,
                        projections: 0,
                        projection_head: None,
                    }
                )
                .is_ok()
        );
        self.live += 1;
    }
    pub(crate) fn publish_empty(&mut self, id: ContextId) {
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
    fn key(&self, id: ContextId) -> Key<usize> {
        let key = id.directory_position();
        Key::new(self.scope, key.slot(), key.generation())
    }
}

impl super::NestLocator {
    pub(crate) fn has_context_units(self, id: ContextId) -> Result<bool, Error> {
        self.state().acquire(|state| state.context_has_units(id))?
    }
}

impl super::State {
    fn context_record(&mut self, id: ContextId) -> Result<&mut ContextRecord, Error> {
        self.record(id.nest())?;
        let key = self.contexts.index.key(id);
        self.contexts.index.records.get_mut(key).ok_or(Error::Gone)
    }
    pub(crate) fn custody_position(
        &mut self,
        id: ContextId,
    ) -> Result<Option<CustodyPosition>, Error> {
        Ok(self
            .context_record(id)?
            .custody
            .map(|slot| CustodyPosition::new(id, slot)))
    }
    pub(crate) fn prepare_context(&mut self, nest: NestId) -> Result<ContextId, Error> {
        if self.record(nest)?.phase != Phase::Open {
            return Err(Error::Shut);
        }
        self.contexts.index.next_id(nest)
    }
    pub(crate) fn publish_context(&mut self, id: ContextId, slot: Slot) {
        self.contexts.index.publish(id, Some(slot));
    }
    pub(crate) fn check_custody(&mut self, id: ContextId, slot: Slot) -> Result<(), Error> {
        if self.context_record(id)?.custody != Some(slot) {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub(crate) fn begin_context_retirement(&mut self, id: ContextId) -> Result<Phase, Error> {
        let record = self.context_record(id)?;
        if record.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.units != 0 || record.preparing_units != 0 {
            return Ok(Phase::Shutting);
        }
        record.phase = Phase::Draining;
        Ok(Phase::Draining)
    }
    /// Called only by the actual owner after its native custody has returned.
    /// The exact identity and all retained logical edges are checked together.
    pub(crate) fn finish_context_custody(
        &mut self,
        id: ContextId,
        slot: Slot,
    ) -> Result<(), Error> {
        self.check_custody(id, slot)?;
        let record = self.context_record(id)?;
        if record.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.units != 0
            || record.preparing_units != 0
            || record.projections != 0
            || record.projection_head.is_some()
            || record.associations != 0
        {
            return Err(Error::Busy);
        }
        record.custody = None;
        Ok(())
    }
    pub(crate) fn context_has_units(&mut self, id: ContextId) -> Result<bool, Error> {
        Ok(self.context_unit_count(id)? != 0)
    }

    pub(crate) fn context_phase(&mut self, id: ContextId) -> Result<Phase, Error> {
        Ok(self.context_record(id)?.phase)
    }
    pub(crate) fn context_unit_count(&mut self, id: ContextId) -> Result<usize, Error> {
        Ok(self.context_record(id)?.units)
    }
    pub(crate) fn projection_count(&mut self, id: ContextId) -> Result<usize, Error> {
        Ok(self.context_record(id)?.projections)
    }
    pub(crate) fn context_projection(
        &mut self,
        id: ContextId,
    ) -> Result<Option<super::ProjectionId>, Error> {
        Ok(self.context_record(id)?.projection_head)
    }
    pub(super) fn link_context_projection(
        &mut self,
        id: super::ProjectionId,
    ) -> Option<super::ProjectionId> {
        let context = self.context_record(id.context()).expect("retained Context");
        context.projections += 1;
        context.projection_head.replace(id)
    }

    pub(super) fn unlink_context_projection(
        &mut self,
        id: super::ProjectionId,
        next: Option<super::ProjectionId>,
    ) {
        let context = self.context_record(id.context()).expect("retained Context");
        if context.projection_head == Some(id) {
            context.projection_head = next;
        }
        context.projections -= 1;
    }

    // The candidate may belong to a not-yet-published Nest. Publication
    // is performed in the original joint construction commit.
    pub(crate) fn next_context(&self, nest: NestId) -> Result<ContextId, Error> {
        self.contexts.index.next_id(nest)
    }

    pub(super) fn publish_empty_context(&mut self, id: ContextId) {
        self.contexts.index.publish_empty(id);
    }
    pub(crate) fn close_context(&mut self, id: ContextId) -> Result<(), Error> {
        self.close_context_associations(id)?;
        let record = self.context_record(id)?;
        if record.phase == Phase::Open {
            record.phase = Phase::Shutting;
        }
        Ok(())
    }
    pub(crate) fn settle_context(&mut self, id: ContextId) -> Result<(), Error> {
        let record = self.context_record(id)?;
        if record.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.custody.is_some()
            || record.units != 0
            || record.preparing_units != 0
            || record.projections != 0
            || record.projection_head.is_some()
            || record.associations != 0
        {
            return Err(Error::Busy);
        }
        self.contexts.index.settle(self.contexts.index.key(id));
        Ok(())
    }
    pub(crate) fn settle_rootless_context(&mut self, id: ContextId) -> Result<(), Error> {
        self.settle_context(id)
    }
    /// Inspect one logical position; actual owners independently finish native work.
    pub(crate) fn drain_rootless_context(&mut self, nest: NestId) -> Result<bool, Error> {
        let index = &mut self.contexts.index;
        if index.live == 0 {
            return Ok(false);
        }
        let cursor = index.cursor;
        index.cursor = (cursor + 1) % index.records.capacity();
        if let Some((key, _)) = index.records.published_at(cursor) {
            let id = ContextId::at(nest, Key::new((), key.slot(), key.generation()));
            self.close_context(id)?;
            match self.settle_context(id) {
                Ok(()) | Err(Error::Busy) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }
}
impl Nest {
    /// Return the head of this Context’s retained Projection list.
    pub fn context_projection(&self, id: ContextId) -> Result<Option<super::ProjectionId>, Error> {
        self.next_context_projection(id, None)
    }

    /// Follow one retained Projection in this Context. Restart at the head if
    /// the exact cursor has retired.
    pub fn next_context_projection(
        &self,
        id: ContextId,
        after: Option<super::ProjectionId>,
    ) -> Result<Option<super::ProjectionId>, Error> {
        self.state.acquire(|state| {
            let head = state.context_projection(id)?;
            let Some(cursor) = after else { return Ok(head) };
            if cursor.context() != id {
                return Err(Error::Scope);
            }
            state.next_context_projection_link(cursor)
        })?
    }

    /// Observe the exact logical Context and its opaque custody position.
    pub fn observe_context(&self, id: ContextId) -> Result<ContextObservation, Error> {
        self.state
            .acquire(|state| Ok(state.context_record(id)?.observation(id)))?
    }

    pub(crate) fn observe_rootless_context(&self, id: ContextId) -> Result<Phase, Error> {
        self.state.acquire(|state| {
            let record = state.context_record(id)?;
            if record.custody.is_some() {
                return Err(Error::Scope);
            }
            Ok(record.phase)
        })?
    }
    pub fn shut_context(&self, id: ContextId) -> Result<(), Error> {
        self.state.acquire(|state| state.close_context(id))?
    }
}

/// Copyable locator for one generational Context in its original Nest.
/// Actual execution requires a live association and an admitted Unit.
#[derive(Clone, Copy)]
pub(crate) struct ContextRef {
    pub(super) nest: NestLocator,
    position: Key<()>,
}

impl ContextRef {
    /// Only a candidate until the original Bind grant, Unit and Nest are
    /// checked jointly. A caller-supplied identity alone does not admit a Unit.
    pub(crate) fn candidate(nest: &'static Nest, context: ContextId) -> Self {
        Self {
            nest: NestLocator::new(nest, context.nest()),
            position: context.directory_position(),
        }
    }

    pub(crate) fn id(self) -> NestId {
        self.nest.id()
    }

    pub(crate) fn context(self) -> ContextId {
        ContextId::at(self.nest.id(), self.position)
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
        if state.record(self.id())?.phase != Phase::Open
            || state.context_phase(self.context())? != Phase::Open
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
    /// Existing v2 execution may continue within its original open Context.
    /// General domains gain no new entry after their parent closes.
    pub(crate) fn check_continuation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.context_phase(self.context())? != Phase::Open {
            return Err(Error::Shut);
        }
        let parent = state.record(self.id())?;
        if parent.phase == Phase::Open
            || (parent.phase == Phase::Shutting && parent.domain.is_none())
        {
            Ok(())
        } else {
            Err(Error::Shut)
        }
    }

    pub(crate) fn check_retained(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.record(self.id())?.phase == Phase::Draining
            || state.context_phase(self.context())? == Phase::Draining
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
}
