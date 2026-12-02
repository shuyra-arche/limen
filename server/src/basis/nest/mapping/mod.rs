//! Address ownership and retirement of ordinary Usage Mappings.

mod directory;
mod effect;
pub use effect::CpuEffects;
use effect::{EffectSlot, EffectTicket};
mod fixed;
mod project;
mod projection;
mod recovery;
pub(super) use directory::ProjectionIndex;
pub use directory::ProjectionStorage;
pub(super) use effect::DeviceEffects;
pub(crate) use effect::DeviceWork;
pub(crate) use project::ProjectPosition;
pub use project::ProjectRequest;

pub(in crate::basis::nest) use projection::ContextViews;
pub(crate) use projection::Editor;
pub(crate) use projection::UNIT_VIEW_LIMIT;
use projection::cpu_projection_input;
pub(crate) use projection::{Projection, RequesterAudience};
pub use projection::{
    ProjectionId, ProjectionObservation, ProjectionPhase, ProjectionProgress, ProtectRequest,
};

use super::{
    CpuWorker, Error, MappingRetired, MappingRetirement, NestId, NestWorker, Phase, Progress,
    ProjectionRetired, ProjectionRetirement, SpanId, SpanPhase,
};
use crate::{
    basis::{
        cell::{self, AccessId, AccessPreparation, table::CellPage},
        pend::MAX_DEPTH,
    },
    metal::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
        memory::mmu::internal::{Translation, TranslationPhase},
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::{cmp::Ordering, ptr};
use limen_treaty::model::{InternalAddress, NestAddress, NestRange};

/// Additional source obligations held through the same Mapping publication.
pub(crate) trait MappingSource {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error>;
    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        region: cell::CellRegion,
    ) -> Result<(), Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingId(Key<NestId>);

impl MappingId {
    pub fn nest(self) -> NestId {
        self.0.scope()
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

impl super::State {
    pub(crate) fn mapping_range(&mut self, id: MappingId) -> Result<NestRange, Error> {
        Ok(self.mappings.original(id)?.range)
    }

    pub(crate) fn prepare_mapping(
        &mut self,
        context: super::ContextId,
        placement: Placement,
        range: NestRange,
        recoverable: bool,
    ) -> Result<(Insertion, ProjectionId), Error> {
        if self.record(context.nest())?.phase == Phase::Draining
            || self.context_phase(context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        self.allows_new_effect(range)?;
        placement.check(self, context.nest(), range)?;
        if let Placement::Reserved(span) = placement
            && self.spans.is_recoverable(span)? != recoverable
        {
            return Err(Error::Scope);
        }
        self.mappings
            .prepare(context, range, &self.projection_index)
    }

    /// Publish the address and the first independently issued Projection under the same Nest Turn.
    pub(crate) fn publish_mapping(
        &mut self,
        position: Insertion,
        id: ProjectionId,
        placement: Placement,
        range: NestRange,
        target: cell::CellRegion,
        projection: Projection,
        span: Option<crate::basis::pend::Registration>,
    ) {
        self.mappings.publish(
            position,
            Mapping {
                id: id.mapping(),
                target,
                placement,
                range,
                projection_head: None,
                explicitly_closed: false,
                not_removing: 0,
                retained: 0,
                retirement: None,
            },
        );
        self.link_projection(id, projection, span);
    }
}

impl Placement {
    pub(super) fn check(
        self,
        state: &mut super::State,
        nest: NestId,
        range: NestRange,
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
    pub range: NestRange,
    pub target: cell::CellRegion,
}

struct Mapping {
    target: cell::CellRegion,
    projection_head: Option<ProjectionId>,
    /// K counts original views that have not entered Removing. R includes all.
    explicitly_closed: bool,
    not_removing: usize,
    retained: usize,
    id: MappingId,
    placement: Placement,
    range: NestRange,
    retirement: Option<&'static MappingRetirement>,
}

impl Mapping {
    fn admits_project(&self) -> bool {
        !self.explicitly_closed && self.not_removing != 0
    }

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
    retirement_after: NestAddress,
    scope: usize,
    entries: GenerationTable<'static, usize, Mapping>,
    tree: Tree,
}

fn compare(range: NestRange, existing: NestRange) -> Ordering {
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
        let scope = ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            retirement_after: NestAddress::new(0),
            scope,
            entries,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(super) fn close(&mut self, id: MappingId) -> Result<(), Error> {
        self.original(id)?.explicitly_closed = true;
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

    pub(super) fn at(&self, address: NestAddress) -> Option<MappingObservation> {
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

    fn first_in(&self, span: SpanId, range: NestRange) -> Option<MappingId> {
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

    fn position(&self, range: NestRange) -> Result<Insertion, Error> {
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

    pub(super) fn overlaps(&self, range: NestRange) -> bool {
        self.position(range).is_err()
    }

    fn prepare(
        &self,
        context: super::ContextId,
        range: NestRange,
        views: &ProjectionIndex,
    ) -> Result<(Insertion, ProjectionId), Error> {
        let position = self.position(range)?;
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok((
            position,
            ProjectionId {
                mapping: MappingId(Key::new(context.nest(), key.slot(), key.generation())),
                context,
                position: views.prepare()?,
            },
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
    ticket: EffectTicket,
    failed_install: bool,
}

/// The exact NestWorker owner is the bounded native step receiver. It does
/// not expose another mapping index or forget a failed preparation.
pub(crate) struct Work {
    slots: &'static mut [EffectSlot<Translation<CellPage>>],
    pub(super) prepared: Option<Translation<CellPage>>,
    pub(super) active: Option<ActiveWork>,
}

impl ActiveWork {
    pub(in crate::basis::nest) fn id(&self) -> ProjectionId {
        self.ticket.projection
    }
}

impl Work {
    pub(crate) fn with_effects<const E: usize>(effects: &'static mut CpuEffects<E>) -> Self {
        Self::new(effects.slots())
    }

    pub(super) fn new(slots: &'static mut [EffectSlot<Translation<CellPage>>]) -> Self {
        Self {
            slots,
            prepared: None,
            active: None,
        }
    }

    fn free_effect(&self) -> Result<crate::metal::identity::treaty::Slot, Error> {
        EffectSlot::vacant(self.slots)
    }

    fn publish_effect(&mut self, slot: crate::metal::identity::treaty::Slot, id: ProjectionId) {
        let effect = self.prepared.take().expect("preflighted original leaf");
        self.slots[slot.index()].publish(id, effect);
    }

    fn effect(&self, ticket: EffectTicket) -> Result<&Translation<CellPage>, Error> {
        self.slots
            .get(ticket.slot.index())
            .ok_or(Error::Scope)?
            .retained(ticket.projection)
    }

    fn lease(&mut self, ticket: EffectTicket) -> Result<(), Error> {
        if let Some(active) = &self.active {
            return if active.ticket == ticket {
                Ok(())
            } else {
                Err(Error::Busy)
            };
        }
        self.slots
            .get_mut(ticket.slot.index())
            .ok_or(Error::Scope)?
            .lease(ticket.projection)?;
        self.active = Some(ActiveWork {
            ticket,
            failed_install: false,
        });
        Ok(())
    }

    fn editing(&self, ticket: EffectTicket) -> &Translation<CellPage> {
        self.slots[ticket.slot.index()]
            .editing(ticket.projection)
            .expect("original leased effect")
    }

    fn editing_mut(&mut self, ticket: EffectTicket) -> &mut Translation<CellPage> {
        self.slots[ticket.slot.index()]
            .editing_mut(ticket.projection)
            .expect("original leased effect")
    }

    fn finish(&mut self, returned: bool) {
        let original = self.active.take().expect("original leased effect");
        self.slots[original.ticket.slot.index()].finish(original.id(), returned);
    }
}

impl<W> NestWorker<'_, '_, W> {
    /// Inspect the exact retained address relation, including a partially
    /// installed or withdrawing Mapping. Observation grants no access.
    pub fn observe_mapping(&self, id: MappingId) -> Result<MappingObservation, Error> {
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            Ok(state.mappings.original(id)?.relation())
        })?
    }

    /// Look up one byte in the original half-open address index. A Span
    /// reservation or a vacant slot has no Mapping target.
    pub fn mapping_at(&self, address: NestAddress) -> Result<Option<MappingObservation>, Error> {
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            Ok(state.mappings.at(address))
        })?
    }
}

impl CpuWorker<'_, '_> {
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
    ) -> Result<ProjectionId, Error> {
        unsafe {
            self.map_checked::<{ 5 + MAX_DEPTH }>(
                placement.into(),
                address,
                receiver,
                access,
                None,
                mode,
            )
        }
    }

    pub(crate) unsafe fn map_checked<const TURNS: usize>(
        &mut self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        source: Option<&dyn MappingSource>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        unsafe {
            self.projection_editor()
                .map_checked::<TURNS>(placement, address, receiver, access, source, mode)
        }
    }
}

/// The Cell preparation, selected logical range and original Span grant discovered
/// before taking the joint Turn. Publication revalidates all three under protection.
pub(in crate::basis::nest) struct MapInput {
    placement: Placement,
    range: NestRange,
    access: cell::PreparedAccess,
    leaf: crate::metal::memory::mmu::treaty::LeafAccess,
    authorization: Option<crate::basis::pend::Registration>,
    qualification: &'static super::Qualification,
}

impl Editor<'_, '_, '_> {
    pub(in crate::basis::nest) fn map_input(
        &self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        recoverable: bool,
        mode: TurnMode,
    ) -> Result<MapInput, Error> {
        if self.work.prepared.is_some() {
            return Err(Error::Busy);
        }
        let (input, leaf) = cpu_projection_input(receiver, access).map_err(Error::Cell)?;
        let physical = input.physical();
        let range: limen_treaty::model::NestRange =
            address.range(physical.length()).ok_or(Error::Scope)?.into();
        let binding = self.binding;
        let qualification = binding.qualification()?;
        let authorization = binding.state().acquire(|state| {
            state.prepare_mapping(binding.context(), placement, range, recoverable)?;
            match placement {
                Placement::Reserved(span) => state.spans.authorization(span),
                Placement::Standalone => Ok(None),
            }
        })??;
        if self.root.has_pending_edit() {
            return Err(Error::Table(super::TableError::State));
        }
        if !self
            .root
            .admits_span(super::cpu_range(range), mode)
            .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        self.work.free_effect()?;
        Ok(MapInput {
            placement,
            range,
            access: input,
            leaf,
            authorization,
            qualification,
        })
    }

    pub(in crate::basis::nest) fn stage_map<'a>(
        &mut self,
        input: &'a MapInput,
        source: Option<&dyn MappingSource>,
        plan: &mut TurnPlan<'a, '_>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        plan.insert(self.binding.state()).expect("original Nest");
        input.qualification.plan(plan)?;
        input.access.plan(plan);
        if let Some(source) = source {
            source.plan(plan)?;
        }
        if let Some(grant) = input.authorization {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        let physical = input.access.physical();
        let address = super::cpu_range(input.range).start();
        let translation = self
            .root
            .prepare_translation(
                address,
                physical.start(),
                physical.length(),
                input.leaf,
                mode,
            )
            .map_err(Error::Table)?;
        self.work.prepared = Some(translation);
        Ok(())
    }

    pub(in crate::basis::nest) fn publish_map(
        &mut self,
        held: &mut TurnAccess<'_>,
        candidate: &MapInput,
        source: Option<&dyn MappingSource>,
        context_permit: Option<crate::basis::pend::HoldingAccess<super::ContextPermit>>,
    ) -> Result<ProjectionId, Error> {
        candidate.qualification.check_open(held)?;
        let binding = self.binding;
        let input = &candidate.access;
        let (placement, range, leaf, authorization) = (
            candidate.placement,
            candidate.range,
            candidate.leaf,
            candidate.authorization,
        );
        let physical = input.physical();
        let state = held.access(binding.state()).expect("original Nest");
        let (position, projection) = state.prepare_mapping(
            binding.context(),
            placement,
            range,
            context_permit.is_some(),
        )?;
        let audience = state.cpu_audience(projection.context(), input.audience)?;
        let effect = self.work.free_effect()?;
        if let Some(source) = source {
            let Placement::Reserved(span) = placement else {
                return Err(Error::Scope);
            };
            let interval = state.spans.observe(span)?.range;
            source.validate(held, interval, range, input.region())?;
        }

        let translation = self
            .work
            .prepared
            .as_ref()
            .expect("original leaf preparation");
        if translation.phase() != TranslationPhase::Prepared
            || translation.physical() != physical
            || NestRange::from(translation.range()) != range
            || translation.access() != leaf
        {
            return Err(Error::Cell(cell::Error::Scope));
        }
        let (view, span_registration) = Projection::adopt(
            input,
            projection,
            audience,
            context_permit,
            authorization,
            Some(effect),
            held,
        )?;
        let state = held.access(binding.state()).expect("original Nest");
        self.work.publish_effect(effect, projection);
        state.publish_mapping(
            position,
            projection,
            placement,
            range,
            input.region(),
            view,
            span_registration,
        );
        Ok(projection)
    }

    pub(crate) unsafe fn map_checked<const TURNS: usize>(
        &mut self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        source: Option<&dyn MappingSource>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        let candidate = self.map_input(placement, address, receiver, access, false, mode)?;
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut plan = workspace.plan();
        self.stage_map(&candidate, source, &mut plan, mode)?;
        let result = plan
            .acquire(mode, |held| {
                self.publish_map(held, &candidate, source, None)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}

impl<W> NestWorker<'_, '_, W> {
    /// Observe the final release of the exact address relation.
    pub fn observe_retirement(
        &self,
        id: MappingId,
        receiver: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = self.locator;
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
        let binding = self.locator;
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
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            state.mappings.close(id)
        })?
    }
}

impl CpuWorker<'_, '_> {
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
        let mapping = self.locator.state().acquire(|state| {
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
            if let Some(id) = self
                .locator
                .state()
                .acquire(|state| state.at_endpoints(mapping, self.context()))??
            {
                unsafe { self.advance_projection(id, mode) }?;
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
            .filter(|work| work.id() == id)
            .ok_or(Error::State)?;
        let translation = self.work.editing(work.ticket);
        let result = self.binding.nest.complete_projection_removal(
            id,
            translation.range().into(),
            mode,
            |view, cell| {
                if view.ticket(id)? != work.ticket {
                    return Err(Error::State);
                }
                view.finish_access(cell, id, translation)
            },
        )?;
        self.work.finish(false);
        Ok(result)
    }
}

impl super::NestLocator {
    pub(crate) fn publish_fixed_view(
        self,
        context: super::ContextId,
        permit: crate::basis::pend::HoldingAccess<super::ContextPermit>,
        range: NestRange,
        input: &cell::PreparedAccess,
        held: &mut TurnAccess<'_>,
    ) -> Result<ProjectionId, Error> {
        let state = held.access(self.state()).expect("original Nest");
        if state.context_phase(context)? != Phase::Open {
            return Err(Error::Shut);
        }
        if *state.context_unit_count(context)? != 0 {
            return Err(Error::Busy);
        }
        if *state.projection_count(context)? >= UNIT_VIEW_LIMIT {
            return Err(Error::Capacity);
        }
        let placement = Placement::Standalone;
        let (position, id) = state.prepare_mapping(context, placement, range, false)?;
        let audience = state.cpu_audience(context, input.audience)?;
        let (mut projection, _) =
            Projection::adopt(input, id, audience, Some(permit), None, None, held)?;
        projection.activate();
        held.access(self.state())
            .expect("original Nest")
            .publish_mapping(
                position,
                id,
                placement,
                range,
                input.region(),
                projection,
                None,
            );
        Ok(id)
    }

    pub(crate) fn settle_fixed_projection(
        self,
        id: ProjectionId,
        range: NestRange,
        physical: limen_treaty::model::PhysicalRange,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        self.complete_projection_removal(id, range, mode, |projection, cell| {
            if projection.effect_slot().is_some() {
                return Err(Error::Scope);
            }
            projection
                .access
                .finish_locked(cell, id.consumer(), physical, projection.rights, None)
                .map_err(Error::Cell)
        })
    }

    pub(crate) fn settle_device_projection(
        self,
        id: ProjectionId,
        range: NestRange,
        physical: limen_treaty::model::PhysicalRange,
        rights: cell::Rights,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        self.complete_projection_removal(id, range, mode, |projection, cell| {
            if projection.effect_slot() != crate::metal::identity::treaty::Slot::new(0) {
                return Err(Error::State);
            }
            projection
                .access
                .finish_locked(cell, id.consumer(), physical, rights, None)
                .map_err(Error::Cell)
        })
    }

    fn complete_projection_removal(
        self,
        id: ProjectionId,
        range: NestRange,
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
            if view.projection.phase() != ProjectionPhase::Removing || view.range != range {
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
            state.unlink_projection(id);
            if last {
                if let Some(record) = state
                    .requests
                    .iter_mut()
                    .find(|e| e.origin.is_some_and(|v| v.0 == mapping_id))
                {
                    record.origin = None;
                }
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

impl super::State {
    pub(super) fn close_next_source_mapping(&mut self, id: SpanId) -> Result<(), Error> {
        let pos = self
            .spans
            .next_mapping_slot(id, self.mappings.entries.capacity())?;
        let map = self
            .mappings
            .entries
            .published_at(pos)
            .and_then(|(_, m)| (m.placement == Placement::Reserved(id)).then_some(m.id));
        if let Some(map) = map {
            self.mappings.close(map)?;
        }
        Ok(())
    }
}
