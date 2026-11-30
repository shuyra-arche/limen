//! Address ownership and retirement of ordinary LocalRoot Mappings.

mod projection;

use projection::{Projection, projection_input};
pub use projection::{ProjectionId, ProjectionObservation, ProjectionPhase, ProjectionProgress};

use super::{
    Error, LocalNest, MappingRetired, MappingRetirement, NestId, Phase, Progress, SpanId, SpanPhase,
};
use crate::{
    basis::{
        cell::{self, AccessId, AccessPreparation, table::CellPage},
        pend::MAX_DEPTH,
    },
    metal::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
        memory::mmu::internal::{LocalTranslation, TranslationPhase},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::{cmp::Ordering, ptr};
use limen_treaty::model::{InternalAddress, InternalRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingId(Key<NestId>);

impl MappingId {
    pub fn nest(self) -> NestId {
        self.0.scope()
    }

    pub fn projection(self) -> ProjectionId {
        ProjectionId(self.0)
    }
}

/// Address ownership selected by the caller for this Mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    Standalone,
    Reserved(SpanId),
}

impl From<SpanId> for Placement {
    fn from(span: SpanId) -> Self {
        Self::Reserved(span)
    }
}

impl Placement {
    pub(super) fn check(
        self,
        state: &mut super::State,
        nest: NestId,
        range: InternalRange,
    ) -> Result<(), Error> {
        match self {
            Self::Reserved(span) => state.spans.check_map(span, range),
            Self::Standalone => {
                if state.record(nest)?.phase != Phase::Open {
                    return Err(Error::Shut);
                }
                state.spans.position(range).map(|_| ())
            }
        }
    }
}

/// The relation retained by the address owner from Map through settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingObservation {
    pub id: MappingId,
    pub placement: Placement,
    pub range: InternalRange,
    pub target: cell::CellRegion,
}

struct Mapping {
    target: cell::CellRegion,
    id: MappingId,
    placement: Placement,
    range: InternalRange,
    retirement: Option<&'static MappingRetirement>,
    projection: Projection,
}

impl Mapping {
    fn relation(&self) -> MappingObservation {
        MappingObservation {
            id: self.id,
            placement: self.placement,
            range: self.range,
            target: self.target,
        }
    }
}

pub struct MappingStorage<const CAPACITY: usize> {
    entries: [Entry<Mapping>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> MappingStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for MappingStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct MappingIndex {
    scope: usize,
    entries: GenerationTable<'static, usize, Mapping>,
    tree: Tree,
}

fn compare(range: InternalRange, existing: InternalRange) -> Ordering {
    if range.end() <= existing.start() {
        Ordering::Less
    } else if range.start() >= existing.end() {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

impl MappingIndex {
    pub(super) fn new<const CAPACITY: usize>(
        storage: &'static mut MappingStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let scope = ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            scope,
            entries,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(super) fn first(&self) -> Option<MappingId> {
        let slot = self.tree.first()?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Mapping")
                .1
                .id,
        )
    }

    fn at(&self, address: InternalAddress) -> Option<MappingObservation> {
        let slot = self.tree.find(|slot| {
            let (_, mapping) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Mapping");
            if address < mapping.range.start() {
                Ordering::Less
            } else if address >= mapping.range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Mapping")
                .1
                .relation(),
        )
    }

    fn first_in(&self, span: SpanId, range: InternalRange) -> Option<MappingId> {
        let slot = self.tree.lower_bound(|slot| {
            let mapping = self
                .entries
                .published_at(slot.index())
                .expect("indexed Mapping")
                .1;
            range.start().cmp(&mapping.range.start())
        })?;
        let mapping = self
            .entries
            .published_at(slot.index())
            .expect("indexed Mapping")
            .1;
        (mapping.placement == Placement::Reserved(span) && range.covers(mapping.range))
            .then_some(mapping.id)
    }

    fn position(&self, range: InternalRange) -> Result<Insertion, Error> {
        self.tree
            .prepare(|slot| {
                let (_, mapping) = self
                    .entries
                    .published_at(slot.index())
                    .expect("original indexed Mapping");
                compare(range, mapping.range)
            })
            .map_err(|_| Error::Conflict)
    }

    pub(super) fn overlaps(&self, range: InternalRange) -> bool {
        self.position(range).is_err()
    }

    fn prepare(&self, nest: NestId, range: InternalRange) -> Result<(Insertion, MappingId), Error> {
        let position = self.position(range)?;
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok((
            position,
            MappingId(Key::new(nest, key.slot(), key.generation())),
        ))
    }

    fn publish(&mut self, position: Insertion, mapping: Mapping) {
        let id = mapping.id;
        let reservation = self.entries.reserve().expect("preflighted Mapping slot");
        let key = reservation.key();
        assert_eq!(id.0.slot(), key.slot());
        assert_eq!(id.0.generation(), key.generation());
        assert!(self.entries.publish(reservation, mapping).is_ok());
        self.tree.insert(key.slot(), position);
    }

    fn key(&self, id: MappingId) -> Key<usize> {
        Key::new(self.scope, id.0.slot(), id.0.generation())
    }

    fn original(&mut self, id: MappingId) -> Result<&mut Mapping, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|mapping| mapping.id == id)
            .ok_or(Error::Gone)
    }

    fn settle(&mut self, id: MappingId) {
        let key = self.key(id);
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original indexed Mapping");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached Mapping");
        self.entries.release(reclamation).expect("settled Mapping");
    }
}

pub(super) struct ActiveWork {
    pub(super) id: ProjectionId,
    translation: LocalTranslation<CellPage>,
    failed_install: bool,
}

/// The exact LocalNest owner is the bounded native step receiver. It does
/// not expose another mapping index or forget a failed preparation.
pub(super) struct Work {
    pub(super) prepared: Option<LocalTranslation<CellPage>>,
    pub(super) active: Option<ActiveWork>,
}

impl Work {
    pub(super) const fn new() -> Self {
        Self {
            prepared: None,
            active: None,
        }
    }
}

impl LocalNest<'_, '_> {
    /// Inspect the exact retained address relation, including a partially
    /// installed or withdrawing Mapping. Observation grants no access.
    pub fn observe_mapping(&self, id: MappingId) -> Result<MappingObservation, Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            Ok(state.mappings.original(id)?.relation())
        })?
    }

    /// Look up one byte in the original half-open address index. A Span
    /// reservation or a vacant slot has no Mapping target.
    pub fn mapping_at(
        &self,
        address: InternalAddress,
    ) -> Result<Option<MappingObservation>, Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            Ok(state.mappings.at(address))
        })?
    }

    /// Consume a Prepared access only if the selected placement, Cell authority,
    /// Mapping slot and retained native leaf can jointly admit it.
    /// Failure leaves the original preparation in its original receiver.
    ///
    /// # Safety
    /// The original source's mapped RAM has compatible Normal attributes.
    /// The target interval is not required for the root's execution/stack
    /// or table access continuity; this is the admitted exclusive local
    /// Processor scope, not a remote or device translation.
    pub unsafe fn map(
        &mut self,
        placement: impl Into<Placement>,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MappingId, Error> {
        if self.work.prepared.is_some() {
            return Err(Error::Busy);
        }
        let (input, leaf) = projection_input(receiver, access).map_err(Error::Cell)?;
        let physical = input.physical();
        let range = address.range(physical.length()).ok_or(Error::Scope)?;
        let placement = placement.into();
        let binding = self.binding;
        let authorization = binding.state().acquire(|state| {
            if state.record(binding.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            placement.check(state, binding.id(), range)?;
            state.mappings.prepare(binding.id(), range)?;
            match placement {
                Placement::Reserved(span) => state.spans.authorization(span),
                Placement::Standalone => Ok(None),
            }
        })??;
        self.check_layout(placement, range, mode)?;
        let mut workspace = TurnWorkspace::<{ 4 + MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        input.plan(&mut plan);
        if let Some(authorization) = authorization {
            authorization
                .plan_admission(&mut plan)
                .map_err(Error::Pend)?;
        }
        let translation = self
            .root
            .prepare_translation(address, physical.start(), physical.length(), leaf, mode)
            .map_err(Error::Table)?;
        self.work.prepared = Some(translation);

        let committed = plan
            .acquire(mode, |held| {
                let state = held.access(binding.state()).expect("original Nest");
                if state.record(binding.id())?.phase == Phase::Draining {
                    return Err(Error::Shut);
                }
                placement.check(state, binding.id(), range)?;
                let (position, id) = state.mappings.prepare(binding.id(), range)?;
                let projection = id.projection();
                let prepared_authorization = authorization
                    .map(|source| source.prepare_use(held, projection.target()))
                    .transpose()
                    .map_err(Error::Pend)?;
                let translation = self
                    .work
                    .prepared
                    .as_ref()
                    .expect("original leaf preparation");
                if translation.phase() != TranslationPhase::Prepared
                    || translation.physical() != physical
                    || translation.range() != range
                    || translation.access() != leaf
                {
                    return Err(Error::Cell(cell::Error::Scope));
                }
                let accepted = input
                    .accept(held, projection.consumer(), projection.context())
                    .map_err(Error::Cell)?;
                let authorization = prepared_authorization.map(|prepared| prepared.publish(held));
                let state = held.access(binding.state()).expect("original Nest");
                state.mappings.publish(
                    position,
                    Mapping {
                        target: input.region(),
                        id,
                        placement,
                        range,
                        retirement: None,
                        projection: Projection::installing(
                            input.rights(),
                            accepted,
                            authorization,
                            self.work
                                .prepared
                                .take()
                                .expect("original leaf preparation"),
                        ),
                    },
                );
                Ok(id)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);

        if committed.is_err() {
            // A failed cancellation retains the original claim in the local
            // owner. No CellAccess has been accepted; retry cleanup explicitly.
            self.cancel_preparation(mode)?;
        }
        committed
    }

    /// Register a prepaid observer for the final retirement of the exact
    /// local Mapping. Registration checks its current revision. The same
    /// observation follows later accepted revisions of this Mapping.
    pub fn observe_retirement(
        &self,
        id: MappingId,
        revision: u64,
        receiver: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = self.binding;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            state.record(binding.id())?;
            let mapping = state.mappings.original(id)?;
            if mapping.projection.revision != revision {
                return Err(Error::Scope);
            }
            if mapping
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, revision)?;
            let state = held.access(binding.state()).expect("original Nest");
            state
                .mappings
                .original(id)
                .expect("validated original Mapping")
                .retirement = Some(receiver);
            Ok(())
        })?
    }

    /// Retirement is a one-way decision. The original address index and
    /// access are retained even if installation never finished.
    pub fn begin_unmap(&mut self, id: MappingId) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            state.mappings.original(id)?.projection.phase = ProjectionPhase::Removing;
            Ok(())
        })?
    }

    /// Resume the original shutdown after a revoke handoff or a lost hint.
    ///
    /// # Safety
    /// All independent users of this Span have stopped and cannot reenter
    /// the original revision. Retain the exclusive local translation scope.
    pub unsafe fn advance_revoked_span(
        &mut self,
        id: SpanId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        let mapping = self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let span = state.spans.observe(id)?;
            if span.phase != SpanPhase::Shutting {
                return Err(Error::State);
            }
            Ok(state.mappings.first_in(id, span.range))
        })??;
        if let Some(mapping) = mapping {
            self.begin_unmap(mapping)?;
            unsafe { self.advance_projection(mapping.projection(), mode) }?;
            return Ok(Progress::Pending);
        }
        self.finish_release_span(id)?;
        Ok(Progress::Retired)
    }

    // Release the index and publish its receipt in the same commit that
    // settles the final projection's accesses and continuous registration.
    fn settle_mapping(
        &mut self,
        id: MappingId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        let binding = self.binding;
        let (slot, retirement, authorization) = binding.state().acquire(|state| {
            let original = state.mappings.original(id)?;
            Ok::<_, Error>((
                original.projection.access.slot(),
                original.retirement,
                original.projection.authorization,
            ))
        })??;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(receiver) = retirement {
            receiver.plan(&mut plan);
        }
        if let Some(authorization) = authorization {
            authorization.plan_branch(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            let original = state.mappings.original(id)?;
            if original.projection.phase != ProjectionPhase::Removing {
                return Err(Error::State);
            }
            if original.retirement.map(ptr::from_ref) != retirement.map(ptr::from_ref) {
                // An observer attached since the snapshot. Retry with its
                // actual Turn before changing any of the original records.
                return Err(Error::Busy);
            }
            let observed_revision = retirement
                .map(|receiver| receiver.pending_revision(held, id))
                .transpose()?;
            let receipt = {
                let (state, mut cell_locked) = slot.together(held, binding.state());
                let original = state
                    .mappings
                    .original(id)
                    .expect("validated original Mapping");
                let work = self.work.active.as_ref().expect("removed original work");
                if work.translation.range() != original.range {
                    return Err(Error::Scope);
                }
                original.projection.finish_access(
                    &mut cell_locked,
                    id.projection(),
                    &work.translation,
                )?;
                observed_revision.map(|observed_revision| {
                    let snapshot = original.observation();
                    MappingRetired {
                        mapping: id,
                        placement: snapshot.placement,
                        range: snapshot.range,
                        observed_revision,
                        revision: snapshot.revision,
                        target_revision: snapshot.target.map(|(revision, _)| revision),
                        access: snapshot.access,
                        target_access: snapshot.target_access,
                    }
                })
            };
            // Completion is retained in the same Turn as both accepted
            // uses settle and the original Mapping index entry is removed.
            if let Some((receiver, receipt)) = retirement.zip(receipt) {
                receiver.complete(held, receipt);
            }
            if let Some(authorization) = authorization {
                authorization
                    .unregister(held)
                    .expect("original Projection registration");
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.mappings.settle(id);
            self.work.active = None;
            Ok(ProjectionProgress::Removed)
        })?
    }
}
