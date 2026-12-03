//! Logical Context identities, custody positions, relationships and retirement.

pub(crate) mod association;
mod authority;
pub(crate) mod members;
pub use association::AssociationStorage;
pub use authority::{
    ContextClose, ContextOperation, ContextPermit, ContextPublication, ContextRights,
};
pub use members::MemberStorage;

use super::{ContextId, Error, Nest, NestId, Phase};
use crate::metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot};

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

pub(crate) struct ContextRecord {
    pub(crate) view: ContextObservation,
    associations: usize,
    association_head: Option<Slot>,
    pub(super) units: usize,
    pub(super) preparing_units: usize,
    projections: usize,
    projection: Option<super::ProjectionId>,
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

pub(crate) struct ContextIndex {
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
    fn publish(&mut self, id: ContextId, custody: Option<CustodyPosition>) {
        let key = self.key(id);
        let reservation = self.records.reserve().expect("preflighted Context");
        assert_eq!(reservation.key(), key);
        assert!(
            self.records
                .publish(
                    reservation,
                    ContextRecord {
                        view: ContextObservation {
                            custody,
                            phase: Phase::Open
                        },
                        associations: 0,
                        association_head: None,
                        units: 0,
                        preparing_units: 0,
                        projections: 0,
                        projection: None,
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
    pub(crate) fn context_record(&mut self, id: ContextId) -> Result<&mut ContextRecord, Error> {
        self.record(id.nest())?;
        let key = self.contexts.key(id);
        self.contexts.records.get_mut(key).ok_or(Error::Gone)
    }
    pub(crate) fn custody_position(
        &mut self,
        id: ContextId,
    ) -> Result<Option<CustodyPosition>, Error> {
        Ok(self.context_record(id)?.view.custody)
    }
    pub(crate) fn prepare_context(&mut self, nest: NestId) -> Result<ContextId, Error> {
        if self.record(nest)?.phase != Phase::Open {
            return Err(Error::Shut);
        }
        self.contexts.next_id(nest)
    }
    pub(crate) fn publish_context(&mut self, id: ContextId, slot: Slot) {
        self.contexts
            .publish(id, Some(CustodyPosition::new(id, slot)));
    }
    pub(crate) fn check_custody(&mut self, id: ContextId, slot: Slot) -> Result<(), Error> {
        if self.context_record(id)?.view.custody != Some(CustodyPosition::new(id, slot)) {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub(crate) fn begin_context_retirement(&mut self, id: ContextId) -> Result<Phase, Error> {
        let record = self.context_record(id)?;
        if record.view.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.units != 0 || record.preparing_units != 0 {
            return Ok(Phase::Shutting);
        }
        record.view.phase = Phase::Draining;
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
        if record.view.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.units != 0
            || record.preparing_units != 0
            || record.projections != 0
            || record.projection.is_some()
            || record.associations != 0
        {
            return Err(Error::Busy);
        }
        record.view.custody = None;
        Ok(())
    }
    pub(crate) fn context_has_units(&mut self, id: ContextId) -> Result<bool, Error> {
        Ok(*self.context_unit_count(id)? != 0)
    }

    pub(crate) fn context_phase(&mut self, id: ContextId) -> Result<Phase, Error> {
        Ok(self.context_record(id)?.view.phase)
    }
    pub(crate) fn context_unit_count(&mut self, id: ContextId) -> Result<&mut usize, Error> {
        Ok(&mut self.context_record(id)?.units)
    }
    pub(crate) fn projection_count(&mut self, id: ContextId) -> Result<&mut usize, Error> {
        Ok(&mut self.context_record(id)?.projections)
    }
    pub(crate) fn context_projection(
        &mut self,
        id: ContextId,
    ) -> Result<Option<super::ProjectionId>, Error> {
        Ok(self.context_record(id)?.projection)
    }
    pub(crate) fn context_head(&mut self, id: ContextId) -> &mut Option<super::ProjectionId> {
        &mut self
            .context_record(id)
            .expect("retained Context")
            .projection
    }
    pub(crate) fn close_context(&mut self, id: ContextId) -> Result<(), Error> {
        self.close_context_associations(id)?;
        let record = self.context_record(id)?;
        if record.view.phase == Phase::Open {
            record.view.phase = Phase::Shutting;
        }
        Ok(())
    }
    pub(crate) fn settle_context(&mut self, id: ContextId) -> Result<(), Error> {
        let record = self.context_record(id)?;
        if record.view.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.view.custody.is_some()
            || record.units != 0
            || record.preparing_units != 0
            || record.projections != 0
            || record.projection.is_some()
            || record.associations != 0
        {
            return Err(Error::Busy);
        }
        self.contexts.settle(self.contexts.key(id));
        Ok(())
    }
    pub(crate) fn settle_rootless_context(&mut self, id: ContextId) -> Result<(), Error> {
        self.settle_context(id)
    }
    /// Inspect one logical position; actual owners independently finish native work.
    pub(crate) fn drain_rootless_context(&mut self, nest: NestId) -> Result<bool, Error> {
        let index = &mut self.contexts;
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
            .acquire(|state| Ok(state.context_record(id)?.view))?
    }

    pub(crate) fn observe_rootless_context(&self, id: ContextId) -> Result<Phase, Error> {
        self.state.acquire(|state| {
            let record = state.context_record(id)?;
            if record.view.custody.is_some() {
                return Err(Error::Scope);
            }
            Ok(record.view.phase)
        })?
    }
    pub fn shut_context(&self, id: ContextId) -> Result<(), Error> {
        self.state.acquire(|state| state.close_context(id))?
    }
}
