//! Address ownership and retirement of ordinary LocalRoot Mappings.

mod device;
mod projection;
mod secondary;
pub(super) use device::DeviceWork;
pub(super) use secondary::Secondaries;
pub use secondary::{ProjectRequest, ProjectionStorage};

pub(super) use projection::Editor;
use projection::{Projection, projection_input};
pub use projection::{
    ProjectionId, ProjectionObservation, ProjectionPhase, ProjectionProgress, ProtectRequest,
};

use super::{
    Error, LocalNest, MappingRetired, MappingRetirement, NestId, Phase, Progress,
    ProjectionRetired, ProjectionRetirement, SpanId, SpanPhase,
};
use crate::{
    basis::{
        cell::{self, AccessId, AccessPreparation, table::CellPage},
        flat::ResidentPage,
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
        ProjectionId::primary(self)
    }
}

#[derive(Clone, Copy)]
enum Backend {
    InstalledCpu,
    Device,
}

impl Backend {
    fn context_phase(
        self,
        state: &mut super::State,
        context: super::ContextId,
    ) -> Result<Phase, Error> {
        match self {
            Self::InstalledCpu => state.active_context(context).map(|(phase, _)| phase),
            Self::Device => state.additional_phase(context),
        }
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
                if state
                    .record(nest)?
                    .domain
                    .is_some_and(|domain| !domain.covers(range))
                {
                    return Err(Error::Scope);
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
    first_peer: Option<ProjectionId>,
    /// K counts views still admitting work. R includes those withdrawing.
    accepting: usize,
    retained: usize,
    id: MappingId,
    placement: Placement,
    range: InternalRange,
    retirement: Option<&'static MappingRetirement>,
    primary: Inline,
}

enum Inline {
    Live(Projection),
    Settled,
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
    retirement_after: InternalAddress,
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
            retirement_after: InternalAddress::new(0),
            scope,
            entries,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(super) fn close(&mut self, id: MappingId) -> Result<(), Error> {
        self.original(id)?.accepting = 0;
        Ok(())
    }

    pub(super) fn next_retirement(&mut self) -> Option<MappingId> {
        let slot = self
            .tree
            .lower_bound(|slot| {
                let (_, mapping) = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Mapping");
                self.retirement_after.cmp(&mapping.range.start())
            })
            .or_else(|| self.tree.first())?;
        let (_, mapping) = self
            .entries
            .published_at(slot.index())
            .expect("indexed Mapping");
        self.retirement_after = mapping.range.end();
        Some(mapping.id)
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

    pub(super) fn has_primary(&mut self, id: MappingId) -> Result<bool, Error> {
        Ok(matches!(self.original(id)?.primary, Inline::Live(_)))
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
        unsafe {
            self.map_checked::<{ 4 + MAX_DEPTH }>(
                placement.into(),
                address,
                receiver,
                access,
                None,
                mode,
            )
        }
    }

    /// Map one original Resident source page into an ordinary reserved CPU span.
    /// Both original roles, the publication and the Cell are checked in the
    /// same Turn that accepts the access. This is a one-shot source selection.
    ///
    /// # Safety
    /// The local native mapping requirements of [Self::map] apply.
    pub unsafe fn map_resident(
        &mut self,
        span: SpanId,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        page: &ResidentPage<'_>,
        mode: TurnMode,
    ) -> Result<MappingId, Error> {
        unsafe {
            self.map_checked::<{ 7 + MAX_DEPTH }>(
                Placement::Reserved(span),
                address,
                receiver,
                access,
                Some(page),
                mode,
            )
        }
    }

    unsafe fn map_checked<const TURNS: usize>(
        &mut self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        resident: Option<&ResidentPage<'_>>,
        mode: TurnMode,
    ) -> Result<MappingId, Error> {
        if self.work.prepared.is_some() {
            return Err(Error::Busy);
        }
        let (input, leaf) = projection_input(receiver, access).map_err(Error::Cell)?;
        let physical = input.physical();
        let range = address.range(physical.length()).ok_or(Error::Scope)?;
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
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        input.plan(&mut plan);
        if let Some(page) = resident {
            page.plan(&mut plan).map_err(Error::Flat)?;
        }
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
                if let Some(page) = resident {
                    let Placement::Reserved(span) = placement else {
                        return Err(Error::Scope);
                    };
                    let interval = state.spans.observe(span)?.range;
                    page.validate(held, interval, range, input.region())
                        .map_err(Error::Flat)?;
                }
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
                    .accept(
                        held,
                        projection.consumer(),
                        cell::Audience::Cpu(projection.context()),
                    )
                    .map_err(Error::Cell)?;
                let authorization = prepared_authorization.map(|prepared| prepared.publish(held));
                let state = held.access(binding.state()).expect("original Nest");
                state.mappings.publish(
                    position,
                    Mapping {
                        target: input.region(),
                        first_peer: None,
                        accepting: 1,
                        retained: 1,
                        id,
                        placement,
                        range,
                        retirement: None,
                        primary: Inline::Live(Projection::installing(
                            input.rights(),
                            accepted,
                            authorization,
                            self.work
                                .prepared
                                .take()
                                .expect("original leaf preparation"),
                        )),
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

    /// Observe the final release of the exact address relation.
    pub fn observe_retirement(
        &self,
        id: MappingId,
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
            if mapping
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, ())?;
            held.access(binding.state())
                .expect("original Nest")
                .mappings
                .original(id)
                .expect("validated original Mapping")
                .retirement = Some(receiver);
            Ok(())
        })?
    }

    /// Observe one original projection independently of its siblings and Mapping.
    pub fn observe_projection_retirement(
        &self,
        id: ProjectionId,
        revision: u64,
        receiver: &'static ProjectionRetirement,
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
            let projection = state.view(id)?.projection;
            if projection.revision != revision {
                return Err(Error::Scope);
            }
            if projection
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, revision)?;
            held.access(binding.state())
                .expect("original Nest")
                .view(id)
                .expect("validated original Projection")
                .projection
                .retirement = Some(receiver);
            Ok(())
        })?
    }

    /// Retirement is a one-way decision. The original address index and
    /// access are retained even if installation never finished.
    pub fn begin_unmap(&mut self, id: MappingId) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            state.mappings.close(id)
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
            if state.mappings.first_in(id, span.range).is_none() {
                return Ok((false, None));
            }
            let slot = state
                .spans
                .next_mapping_slot(id, state.mappings.entries.capacity())?;
            let next = state
                .mappings
                .entries
                .published_at(slot)
                .and_then(|(_, mapping)| {
                    (mapping.placement == Placement::Reserved(id)).then_some(mapping.id)
                });
            Ok((true, next))
        })??;
        if let Some(mapping) = mapping.1 {
            self.begin_unmap(mapping)?;
            if self
                .binding
                .state()
                .acquire(|state| state.mappings.has_primary(mapping))??
            {
                unsafe { self.advance_projection(mapping.projection(), mode) }?;
            }
            return Ok(Progress::Pending);
        }
        if mapping.0 {
            return Ok(Progress::Pending);
        }
        self.finish_release_span(id)?;
        Ok(Progress::Retired)
    }
}

impl Editor<'_, '_, '_> {
    // Release only the original projection. The last native withdrawal owns
    // the address index and any observation of the original Mapping.
    fn settle_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        let work = self
            .work
            .active
            .as_ref()
            .filter(|work| work.id == id)
            .ok_or(Error::State)?;
        let result = self.binding.complete_projection_removal(
            id,
            work.translation.range(),
            mode,
            |view, cell| view.finish_access(cell, id, &work.translation),
        )?;
        self.work.active = None;
        Ok(result)
    }
}

impl super::Binding {
    fn complete_projection_removal(
        self,
        id: ProjectionId,
        range: InternalRange,
        mode: TurnMode,
        finish: impl FnOnce(&Projection, &mut cell::CellTurn<'_>) -> Result<(), Error>,
    ) -> Result<ProjectionProgress, Error> {
        let binding = self;
        let mapping_id = id.mapping();
        let (slot, retirement, projection_retirement, protect_result, grants) =
            binding.state().acquire(|state| {
                let retirement = state.mappings.original(mapping_id)?.retirement;
                let view = state.view(id)?.projection;
                Ok::<_, Error>((
                    view.access.slot(),
                    retirement,
                    view.retirement,
                    view.protect_completion(id),
                    state.projection_grants(id)?,
                ))
            })??;
        let mut workspace = TurnWorkspace::<7>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(receiver) = retirement {
            receiver.plan(&mut plan);
        }
        if let Some(receiver) = projection_retirement {
            receiver.plan(&mut plan);
        }
        if let Some((_, receiver)) = protect_result {
            receiver.plan(&mut plan);
        }
        for grant in grants.into_iter().flatten() {
            grant.plan_branch(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            let mapping = state.mappings.original(mapping_id)?;
            if mapping.retirement.map(ptr::from_ref) != retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            let last = mapping.retained == 1;
            let view = state.view(id)?;
            if view.projection.phase != ProjectionPhase::Removing || view.range != range {
                return Err(Error::State);
            }
            if view.projection.retirement.map(ptr::from_ref)
                != projection_retirement.map(ptr::from_ref)
            {
                return Err(Error::Busy);
            }
            let key = |(ticket, receiver)| (ticket, ptr::from_ref(receiver));
            if view.projection.protect_completion(id).map(key) != protect_result.map(key) {
                return Err(Error::Busy);
            }
            let mapping_receipt = MappingRetired {
                mapping: mapping_id,
                placement: view.placement,
                range,
            };
            let snapshot = view.projection.observation(view.placement, range);
            if last && let Some(receiver) = retirement {
                receiver.pending(held, mapping_id)?;
            }
            let projection_receipt = projection_retirement
                .map(|receiver| {
                    Ok::<_, Error>(ProjectionRetired {
                        projection: id,
                        observed_revision: receiver.pending(held, id)?,
                        revision: snapshot.revision,
                        target_revision: snapshot.target.map(|(revision, _)| revision),
                        access: snapshot.access,
                        target_access: snapshot.target_access,
                    })
                })
                .transpose()?;
            let (state, mut cell) = slot.together(held, binding.state());
            let view = state.view(id)?;
            finish(view.projection, &mut cell)?;
            let mapping = state
                .mappings
                .original(mapping_id)
                .expect("retained address");
            mapping.retained -= 1;
            match id.secondary {
                None => mapping.primary = Inline::Settled,
                Some(_) => {
                    let next = state
                        .secondaries
                        .as_mut()
                        .expect("original directory")
                        .reclaim(id);
                    if mapping.first_peer == Some(id) {
                        mapping.first_peer = next;
                    }
                    state.clear_context_projection(id);
                }
            }
            if last {
                state.mappings.settle(mapping_id);
            }
            for grant in grants.into_iter().flatten() {
                grant
                    .unregister(held)
                    .expect("original Projection registration");
            }
            if let Some((ticket, receiver)) = protect_result {
                receiver.complete(held, ticket, super::ProtectOutcome::Withdrawn(ticket));
            }
            if let Some((receiver, receipt)) = projection_retirement.zip(projection_receipt) {
                receiver.complete(held, id, receipt);
            }
            if last && let Some(receiver) = retirement {
                receiver.complete(held, mapping_id, mapping_receipt);
            }
            Ok(ProjectionProgress::Removed)
        })?
    }
}
