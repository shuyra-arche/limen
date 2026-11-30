//! One ordinary Mapping owns its address range and one inline LocalRoot projection.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{InternalAddress, InternalRange};

use crate::{
    basis::{
        cell::{
            self, AcceptedAccess, AccessConsumer, AccessCursor, AccessId, AccessPreparation,
            PreparedAccess, Rights,
            table::{CellPage, TableError},
        },
        pend::{MAX_DEPTH, Registration},
    },
    metal::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
        memory::mmu::{
            internal::TranslationPhase,
            internal::{LocalTranslation, PAGE_BYTES},
            treaty::LeafAccess,
        },
        sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
    },
};

use super::{
    Binding, Error, LocalNest, MappingRetired, MappingRetirement, NestId, Phase, Progress, SpanId,
    SpanPhase,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingId(pub(super) Key<NestId>);

impl MappingId {
    pub fn nest(self) -> NestId {
        self.0.scope()
    }

    pub fn projection(self) -> ProjectionId {
        ProjectionId(self.0)
    }

    pub fn consumer(self) -> AccessConsumer {
        self.projection().consumer()
    }
}

/// LocalRoot admits one projection for the entire life of its Mapping.
/// Removing that projection retires its Mapping before either identity is reused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectionId(Key<NestId>);

impl ProjectionId {
    pub fn mapping(self) -> MappingId {
        MappingId(self.0)
    }

    pub fn context(self) -> super::ContextId {
        super::ContextId(self.0.scope())
    }

    fn consumer(self) -> AccessConsumer {
        AccessConsumer(NestId::use_target::<Self>(self.0))
    }
}

fn leaf(rights: Rights) -> Result<LeafAccess, cell::Error> {
    match rights {
        Rights::READ => Ok(LeafAccess::ReadOnly),
        Rights::READ_WRITE => Ok(LeafAccess::ReadWrite),
        _ => Err(cell::Error::Access),
    }
}

fn rights(access: LeafAccess) -> Rights {
    match access {
        LeafAccess::ReadOnly => Rights::READ,
        LeafAccess::ReadWrite => Rights::READ_WRITE,
        LeafAccess::ReadExecute => Rights::READ.union(Rights::EXECUTE),
    }
}

fn mapping_input(
    receiver: &'static AccessPreparation,
    access: AccessId,
) -> Result<(PreparedAccess, LeafAccess), cell::Error> {
    let input = receiver.discover(access)?;
    let physical = input.physical();
    if !physical.length().get().is_multiple_of(PAGE_BYTES) {
        return Err(cell::Error::Access);
    }
    if !physical.start().get().is_multiple_of(PAGE_BYTES) {
        return Err(cell::Error::Scope);
    }
    let leaf = leaf(input.rights())?;
    Ok((input, leaf))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingPhase {
    Installing,
    Active,
    Protecting,
    Removing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingProgress {
    Active,
    Pending,
    Removed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingObservation {
    pub span: SpanId,
    pub range: InternalRange,
    pub rights: Rights,
    pub access: AccessId,
    pub revision: u64,
    pub target: Option<(u64, Rights)>,
    pub target_access: Option<AccessId>,
    pub phase: MappingPhase,
}

struct Protection {
    revision: u64,
    rights: Rights,
    replacement: Option<AcceptedAccess>,
}

struct Mapping {
    id: MappingId,
    span: SpanId,
    range: InternalRange,
    retirement: Option<&'static MappingRetirement>,
    projection: Projection,
}

struct Projection {
    rights: Rights,
    access: AcceptedAccess,
    revision: u64,
    target: Option<Protection>,
    phase: MappingPhase,
    authorization: Option<Registration>,
    // Taken only by the exclusive local owner into its persistent work
    // position while advancing this exact native effect.
    translation: Option<LocalTranslation<CellPage>>,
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
        (mapping.span == span && range.covers(mapping.range)).then_some(mapping.id)
    }

    pub(super) fn revoke(
        &mut self,
        id: MappingId,
        authorization: Registration,
    ) -> Result<(), Error> {
        let mapping = self.original(id)?;
        if mapping.projection.authorization != Some(authorization) {
            return Err(Error::Scope);
        }
        mapping.projection.phase = MappingPhase::Removing;
        Ok(())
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
    pub(super) id: MappingId,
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

impl Binding {
    // Order each native step claim and each positive completion against the
    // original Cell and the whole continuous grant. A step claimed before a
    // close stays covered by the retained access until native withdrawal.
    fn with_projection<R>(
        self,
        id: MappingId,
        mode: TurnMode,
        operation: impl FnOnce(&mut Mapping, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let (slot, grant) = self.state().acquire(|state| {
            let p = &state.mappings.original(id)?.projection;
            Ok::<_, Error>((
                p.access.slot(),
                if p.phase == MappingPhase::Removing {
                    None
                } else {
                    p.authorization
                },
            ))
        })??;
        let mut workspace = TurnWorkspace::<{ 2 + MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(self.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(grant) = grant {
            grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            let grant_open = match grant.map(|g| g.check_admission(held)).transpose() {
                Ok(_) => true,
                Err(crate::basis::pend::Error::Revoked) => false,
                Err(error) => return Err(Error::Pend(error)),
            };
            let (state, mut cell) = slot.together(held, self.state());
            let nest_open = state.record(self.id())?.phase != Phase::Draining;
            let mapping = state.mappings.original(id)?;
            let (span, range) = (mapping.span, mapping.range);
            let span_open = match state.spans.check_map(span, range) {
                Ok(()) => true,
                Err(Error::Shut) => false,
                Err(error) => return Err(error),
            };
            let mapping = state.mappings.original(id)?;
            if !grant_open
                || !nest_open
                || !span_open
                || !mapping
                    .projection
                    .access
                    .admission_open(&cell)
                    .map_err(Error::Cell)?
            {
                mapping.projection.phase = MappingPhase::Removing;
            }
            operation(mapping, &mut cell)
        })?
    }
}

impl LocalNest<'_, '_> {
    /// Consume a Prepared access only if the exact Span, Cell authority,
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
        span: SpanId,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MappingId, Error> {
        if self.work.prepared.is_some() {
            return Err(Error::Busy);
        }
        let (input, leaf) = mapping_input(receiver, access).map_err(Error::Cell)?;
        let physical = input.physical();
        let range = address.range(physical.length()).ok_or(Error::Scope)?;
        let binding = self.binding;
        let authorization = binding.state().acquire(|state| {
            if state.record(binding.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            state.spans.check_map(span, range)?;
            state.mappings.prepare(binding.id(), range)?;
            state.spans.authorization(span)
        })??;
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
                state.spans.check_map(span, range)?;
                let (position, id) = state.mappings.prepare(binding.id(), range)?;
                let prepared_authorization = authorization
                    .map(|source| {
                        source.prepare_use(held, NestId::use_target::<ProjectionId>(id.0))
                    })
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
                let accepted = input.accept(held, id.consumer()).map_err(Error::Cell)?;
                let authorization = prepared_authorization.map(|prepared| prepared.publish(held));
                let state = held.access(binding.state()).expect("original Nest");
                state.mappings.publish(
                    position,
                    Mapping {
                        id,
                        span,
                        range,
                        retirement: None,
                        projection: Projection {
                            rights: input.rights(),
                            access: accepted,
                            revision: 1,
                            target: None,
                            phase: MappingPhase::Installing,
                            authorization,
                            translation: self.work.prepared.take(),
                        },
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

    /// Settle an unaccepted native preparation. It never wrote a leaf.
    pub fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        if let Some(translation) = self.work.prepared.as_mut() {
            assert!(matches!(
                translation.phase(),
                TranslationPhase::Prepared | TranslationPhase::Removing
            ));
            // At most four original, never-written leaves. A failed step
            // retains the exact remaining claims for a later cancellation.
            while translation.phase() != TranslationPhase::Removed {
                unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
            }
            self.work.prepared = None;
        }
        Ok(())
    }

    pub fn observe_mapping(&self, id: MappingId) -> Result<MappingObservation, Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let original = state.mappings.original(id)?;
            let projection = &original.projection;
            Ok(MappingObservation {
                span: original.span,
                range: original.range,
                rights: projection.rights,
                access: projection.access.id(),
                revision: projection.revision,
                target: projection
                    .target
                    .as_ref()
                    .map(|target| (target.revision, target.rights)),
                target_access: projection
                    .target
                    .as_ref()
                    .and_then(|target| target.replacement.as_ref().map(AcceptedAccess::id)),
                phase: projection.phase,
            })
        })?
    }

    /// Close this exact projection while its committed revision still matches.
    /// An accepted Protect keeps both accesses until native retirement completes.
    pub fn unproject(&mut self, id: ProjectionId, revision: u64) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let projection = &mut state.mappings.original(id.mapping())?.projection;
            if projection.revision != revision {
                return Err(Error::State);
            }
            projection.phase = MappingPhase::Removing;
            Ok(())
        })?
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

    /// Admit one complete change of the exact Active revision. Pure
    /// narrowing reuses its accepted access; widening must provide a new
    /// live preparation for all target rights on the same Cell and range.
    /// Failure preserves both the Active revision and original preparation.
    pub fn begin_protect(
        &mut self,
        id: MappingId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static AccessPreparation, AccessId)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        if self.work.prepared.is_some()
            || self.work.active.is_some()
            || self.root.has_pending_edit()
        {
            return Err(Error::Busy);
        }
        if self.root.installed().is_none() {
            return Err(Error::Scope);
        }
        let binding = self.binding;
        let (slot, authorization) = binding.state().acquire(|state| {
            state.record(binding.id())?;
            let original = state.mappings.original(id)?;
            Ok::<_, Error>((
                original.projection.access.slot(),
                original.projection.authorization,
            ))
        })??;
        let input = replacement
            .map(|(receiver, id)| mapping_input(receiver, id).map(|(input, _)| input))
            .transpose()
            .map_err(Error::Cell)?;
        if input
            .as_ref()
            .is_some_and(|input| !ptr::eq(input.slot(), slot) || input.rights() != rights)
        {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<{ 4 + MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(input) = input.as_ref() {
            input.plan(&mut plan);
        }
        if let Some(authorization) = authorization {
            authorization
                .plan_admission(&mut plan)
                .map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            if let Some(authorization) = authorization {
                authorization.check_admission(held).map_err(Error::Pend)?;
            }
            let (next, protection) = {
                let (state, mut cell) = slot.together(held, binding.state());
                if state.record(binding.id())?.phase == Phase::Draining {
                    return Err(Error::Shut);
                }
                let original = state.mappings.original(id)?;
                if !original
                    .projection
                    .access
                    .admission_open(&cell)
                    .map_err(Error::Cell)?
                {
                    return Err(Error::Cell(cell::Error::Shut));
                }
                let (span, range) = (original.span, original.range);
                state.spans.check_map(span, range)?;
                let original = state.mappings.original(id)?;
                if original.projection.phase != MappingPhase::Active {
                    return Err(Error::Busy);
                }
                if original.projection.revision != revision || original.projection.target.is_some()
                {
                    return Err(Error::State);
                }
                let leaf = match (original.projection.rights, rights, input.is_some()) {
                    (Rights::READ_WRITE, Rights::READ, false) => LeafAccess::ReadOnly,
                    (Rights::READ, Rights::READ_WRITE, true) => LeafAccess::ReadWrite,
                    _ => return Err(Error::Scope),
                };
                let next = revision.checked_add(1).ok_or(Error::Exhausted)?;
                let translation = original
                    .projection
                    .translation
                    .as_ref()
                    .ok_or(Error::State)?;
                if translation.range() != range {
                    return Err(Error::Scope);
                }
                if self::rights(translation.access()) != original.projection.rights {
                    return Err(Error::Cell(cell::Error::Access));
                }
                original
                    .projection
                    .access
                    .check_protection(
                        &mut cell,
                        id.consumer(),
                        translation.physical(),
                        original.projection.rights,
                        input.as_ref(),
                    )
                    .map_err(Error::Cell)?;
                let protection = translation.prepare_protection(leaf).map_err(Error::Table)?;
                (next, protection)
            };
            // Every logical and native capacity check has succeeded. The
            // new access's final joint admission is the first possible
            // commit write; nothing fallible follows.
            let replacement = input
                .as_ref()
                .map(|input| input.accept(held, id.consumer()))
                .transpose()
                .map_err(Error::Cell)?;
            let state = held.access(binding.state()).expect("original Nest");
            let original = state.mappings.original(id).expect("validated Mapping");
            original
                .projection
                .translation
                .as_mut()
                .expect("original Translation")
                .begin_protection(protection);
            original.projection.target = Some(Protection {
                revision: next,
                rights,
                replacement,
            });
            original.projection.phase = MappingPhase::Protecting;
            Ok(next)
        })?
    }

    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Mapping retirement as Unmap. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        &mut self,
        cursor: &mut AccessCursor,
        consumer: AccessConsumer,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mapping = MappingId(
            self.id()
                .use_identity::<ProjectionId>(consumer.0)
                .ok_or(Error::Scope)?,
        );
        let binding = self.binding;
        let slot = cursor.slot();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell) = slot.together(held, binding.state());
            state.record(binding.id())?;
            if cursor
                .check_consumer(&mut cell, consumer, access)
                .map_err(Error::Cell)?
            {
                // A live original AccessRecord with no matching Mapping
                // is an invariant failure, not a Gone completion receipt.
                let original = state.mappings.original(mapping).map_err(|_| Error::State)?;
                let owns = |original: &AcceptedAccess| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.projection.access)
                    && !original
                        .projection
                        .target
                        .as_ref()
                        .and_then(|target| target.replacement.as_ref())
                        .is_some_and(owns)
                {
                    return Err(Error::State);
                }
                original.projection.phase = MappingPhase::Removing;
            }
            // The exact owner has accepted retirement or the original
            // record has gone. Only now may the discovery pass advance.
            cursor.acknowledge(&mut cell, access);
            Ok(())
        })?
    }

    /// Retirement is a one-way decision. The original address index and
    /// access are retained even if installation never finished.
    pub fn begin_unmap(&mut self, id: MappingId) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            state.mappings.original(id)?.projection.phase = MappingPhase::Removing;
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
            unsafe { self.advance_mapping(mapping, mode) }?;
            return Ok(Progress::Pending);
        }
        self.finish_release_span(id)?;
        Ok(Progress::Retired)
    }

    /// Drive the actual native effect outside Nest/Cell Turns, then settle
    /// its original Mapping. A Busy acknowledgement retains the work.
    ///
    /// # Safety
    /// All independent users of a removing or protecting mapping have
    /// stopped and cannot reenter the old revision. Retain the original
    /// local root, backing RAM and native control scope.
    pub unsafe fn advance_mapping(
        &mut self,
        id: MappingId,
        mode: TurnMode,
    ) -> Result<MappingProgress, Error> {
        if self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let binding = self.binding;
        if self.work.active.as_ref().is_some_and(|work| work.id != id) {
            return Err(Error::Busy);
        }
        let phase = binding.with_projection(id, mode, |original, _| {
            if self
                .work
                .active
                .as_ref()
                .is_some_and(|work| work.failed_install)
            {
                original.projection.phase = MappingPhase::Removing;
            }
            if original.projection.phase == MappingPhase::Active {
                return Ok(MappingPhase::Active);
            }
            if self.work.active.is_none() {
                self.work.active = Some(ActiveWork {
                    id,
                    translation: original
                        .projection
                        .translation
                        .take()
                        .expect("original Translation"),
                    failed_install: false,
                });
            }
            Ok(original.projection.phase)
        })?;
        if phase == MappingPhase::Active {
            return Ok(MappingProgress::Active);
        }
        let work = self.work.active.as_mut().expect("original native work");
        if phase == MappingPhase::Installing {
            if let Err(error) =
                unsafe { self.root.install_translation(&mut work.translation, mode) }
            {
                let error = Error::from(error);
                if error != Error::Table(TableError::Acquire(TurnAcquireError::Busy)) {
                    work.failed_install = true;
                }
                return Err(error);
            }
            if work.translation.phase() != TranslationPhase::Active {
                return Ok(MappingProgress::Pending);
            }
            return binding.with_projection(id, mode, |original, _| {
                let work = self.work.active.take().expect("installed original work");
                original.projection.translation = Some(work.translation);
                if original.projection.phase == MappingPhase::Installing {
                    original.projection.phase = MappingPhase::Active;
                    Ok(MappingProgress::Active)
                } else {
                    Ok(MappingProgress::Pending)
                }
            });
        }

        if phase == MappingPhase::Protecting {
            if let Err(error) = unsafe { self.root.advance_protection(&mut work.translation, mode) }
            {
                let error = Error::from(error);
                if error != Error::Table(TableError::Acquire(TurnAcquireError::Busy)) {
                    work.failed_install = true;
                }
                return Err(error);
            }
            if work.translation.phase() != TranslationPhase::Active {
                return Ok(MappingProgress::Pending);
            }
            return binding.with_projection(id, mode, |original, cell| {
                if original.projection.phase != MappingPhase::Protecting {
                    return Ok(MappingProgress::Pending);
                }
                let target = original.projection.target.as_ref().ok_or(Error::State)?;
                let work = self.work.active.as_ref().expect("original protection");
                if original.range != work.translation.range()
                    || original.projection.revision.checked_add(1) != Some(target.revision)
                {
                    return Err(Error::State);
                }
                let translation = &work.translation;
                if translation.phase() != TranslationPhase::Active
                    || rights(translation.access()) != target.rights
                {
                    return Err(Error::Cell(cell::Error::Access));
                }
                match (target.rights, target.replacement.as_ref()) {
                    (Rights::READ, None) => original
                        .projection
                        .access
                        .narrow(cell, id.consumer(), translation.physical())
                        .map_err(Error::Cell)?,
                    (Rights::READ_WRITE, Some(replacement)) => original
                        .projection
                        .access
                        .settle_replaced(cell, id.consumer(), replacement, translation.physical())
                        .map_err(Error::Cell)?,
                    _ => return Err(Error::State),
                }
                let target = original.projection.target.take().expect("settled target");
                if let Some(replacement) = target.replacement {
                    original.projection.access = replacement;
                }
                let work = self
                    .work
                    .active
                    .take()
                    .expect("completed original protection");
                original.projection.translation = Some(work.translation);
                original.projection.revision = target.revision;
                original.projection.rights = target.rights;
                original.projection.phase = MappingPhase::Active;
                Ok(MappingProgress::Active)
            });
        }

        unsafe { self.root.remove_translation(&mut work.translation, mode) }
            .map_err(Error::from)?;
        if work.translation.phase() != TranslationPhase::Removed {
            return Ok(MappingProgress::Pending);
        }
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
            if original.projection.phase != MappingPhase::Removing
                || original.projection.translation.is_some()
            {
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
                let target = original.projection.target.as_ref();
                let replacement = target.and_then(|change| change.replacement.as_ref());
                let translation = &work.translation;
                if translation.phase() != TranslationPhase::Removed
                    || (replacement.is_some()
                        && !matches!(
                            translation.access(),
                            LeafAccess::ReadOnly | LeafAccess::ReadWrite
                        ))
                {
                    return Err(Error::Cell(cell::Error::Access));
                }
                original
                    .projection
                    .access
                    .finish_locked(
                        &mut cell_locked,
                        id.consumer(),
                        translation.physical(),
                        rights(translation.access()),
                        replacement,
                    )
                    .map_err(Error::Cell)?;
                observed_revision.map(|observed_revision| MappingRetired {
                    mapping: id,
                    span: original.span,
                    range: original.range,
                    observed_revision,
                    revision: original.projection.revision,
                    target_revision: target.map(|change| change.revision),
                    access: original.projection.access.id(),
                    target_access: replacement.map(AcceptedAccess::id),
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
                    .expect("original Mapping registration");
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.mappings.settle(id);
            self.work.active = None;
            Ok(MappingProgress::Removed)
        })?
    }
}
