//! Caller-paid sparse positions for ordinary projections beyond the inline first view.
use super::super::{ContextId, Error, Nest, State};
use super::{MappingId, NestId, Projection, ProjectionId};
use crate::{
    basis::pend::UseTarget,
    metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError},
};

pub(super) struct Secondary {
    span_grant: Option<crate::basis::pend::Registration>,
    context_previous: Option<ProjectionId>,
    context_next: Option<ProjectionId>,
    previous: Option<ProjectionId>,
    pub(super) next: Option<ProjectionId>,
    pub(super) id: ProjectionId,
    pub(super) projection: Projection,
}

/// Pay for simultaneous additional projections independently of the Mapping directory.
/// Each live or withdrawing extra view occupies one position until settlement.
pub struct ProjectionStorage<const N: usize>([Entry<Secondary>; N]);

impl<const N: usize> ProjectionStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}

impl<const N: usize> Default for ProjectionStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(in super::super) struct Secondaries {
    pub(super) records: GenerationTable<'static, usize, Secondary>,
    scope: usize,
}

impl Secondaries {
    pub(super) fn prepare(
        &self,
        mapping: MappingId,
        context: ContextId,
    ) -> Result<ProjectionId, Error> {
        let key = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(ProjectionId {
            mapping,
            secondary: Some((
                context.directory_position().ok_or(Error::Scope)?,
                Key::new((), key.slot(), key.generation()),
            )),
        })
    }

    pub(super) fn publish(
        &mut self,
        id: ProjectionId,
        projection: Projection,
        next: Option<ProjectionId>,
        context_next: Option<ProjectionId>,
        span_grant: Option<crate::basis::pend::Registration>,
    ) {
        let reservation = self
            .records
            .reserve()
            .expect("preflighted additional Projection");
        let key = id.secondary.expect("additional Projection").1;
        assert_eq!(
            reservation.key(),
            Key::new(self.scope, key.slot(), key.generation())
        );
        assert!(
            self.records
                .publish(
                    reservation,
                    Secondary {
                        id,
                        projection,
                        span_grant,
                        context_previous: None,
                        context_next,
                        previous: None,
                        next,
                    }
                )
                .is_ok()
        );
        if let Some(next) = context_next {
            self.original(next)
                .expect("original Context list")
                .context_previous = Some(id);
        }
        if let Some(next) = next {
            self.original(next).expect("original Mapping list").previous = Some(id);
        }
    }

    pub(super) fn original(&mut self, id: ProjectionId) -> Result<&mut Secondary, Error> {
        let (_, key) = id.secondary.ok_or(Error::Scope)?;
        self.records
            .get_mut(Key::new(self.scope, key.slot(), key.generation()))
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn reclaim(
        &mut self,
        id: ProjectionId,
    ) -> (Option<ProjectionId>, Option<ProjectionId>) {
        let record = self.original(id).expect("settled Projection");
        let (previous, next) = (record.previous, record.next);
        let (context_previous, context_next) = (record.context_previous, record.context_next);
        if let Some(previous) = context_previous {
            self.original(previous)
                .expect("Context predecessor")
                .context_next = context_next;
        }
        if let Some(next) = context_next {
            self.original(next)
                .expect("Context successor")
                .context_previous = context_previous;
        }
        if let Some(previous) = previous {
            self.original(previous).expect("original predecessor").next = next;
        }
        if let Some(next) = next {
            self.original(next).expect("original successor").previous = previous;
        }

        let (_, key) = id.secondary.expect("additional Projection");
        let key = Key::new(self.scope, key.slot(), key.generation());
        self.records
            .detach(key)
            .expect("original additional Projection");
        let (reclaim, _) = self
            .records
            .reclaim(key)
            .expect("detached additional Projection");
        self.records
            .release(reclaim)
            .expect("settled additional Projection");
        (next, context_next)
    }
}

impl State {
    pub(super) fn projection_grants(
        &mut self,
        id: ProjectionId,
    ) -> Result<[Option<crate::basis::pend::Registration>; 2], Error> {
        let direct = self.view(id)?.projection.authorization;
        let span = if id.secondary.is_some() {
            self.secondaries
                .as_mut()
                .ok_or(Error::Gone)?
                .original(id)?
                .span_grant
        } else {
            None
        };
        Ok([direct, span])
    }

    pub(in super::super) fn projection_target(
        &self,
        nest: NestId,
        target: UseTarget,
    ) -> Option<ProjectionId> {
        if let Some(key) = nest.use_identity::<ProjectionId>(target) {
            return Some(ProjectionId::primary(MappingId(key)));
        }
        let key = nest.use_identity::<Secondary>(target)?;
        let directory = self.secondaries.as_ref()?;
        let record =
            directory
                .records
                .get(Key::new(directory.scope, key.slot(), key.generation()))?;
        (record.id.mapping().nest() == nest).then_some(record.id)
    }
}

impl Nest {
    /// Configure sparse projection capacity once, before first publication.
    pub fn track_projections<const N: usize>(
        &mut self,
        storage: &'static mut ProjectionStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let state = self.state.get_mut();
        if state.generation.is_some() || state.secondaries.is_some() {
            return Err(Error::State);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let records = GenerationTable::new(scope, &mut storage.0).map_err(|_| Error::Capacity)?;
        state.secondaries = Some(Secondaries { records, scope });
        Ok(())
    }
}

use super::{Editor, LocalNest, MappingObservation, Phase, Placement, projection_input};
use crate::basis::{
    cell::{AccessId, AccessPreparation},
    nest::ContextPermit,
    pend::{HOLDING_TURNS, HoldingAccess},
};
use crate::metal::sync::treaty::{TurnMode, TurnWorkspace};

/// The trusted address owner selects both endpoints. The receiving processor
/// must still join the original Context branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    pub(super) mapping: MappingId,
    pub(super) context: ContextId,
    pub(super) rights: crate::basis::cell::Rights,
    pub(super) permit: HoldingAccess<ContextPermit>,
}

impl ProjectRequest {
    pub fn context(self) -> ContextId {
        self.context
    }
}

impl LocalNest<'_, '_> {
    /// Select the exact address relation, receiving Context and requested rights.
    /// The secondary owner must still pass the final joint authorization.
    pub fn prepare_project(
        &self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        rights: crate::basis::cell::Rights,
    ) -> Result<ProjectRequest, Error> {
        if mapping.nest() != self.id() || context.nest() != self.id() || context.is_local() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            mapping,
            context,
            rights,
            permit,
        };
        self.binding.state().acquire(|state| {
            state
                .project_position(request, super::Backend::InstalledCpu)
                .map(|_| request)
        })?
    }
}

impl State {
    pub(in super::super) fn remove_cpu_projection(
        &mut self,
        id: ProjectionId,
    ) -> Result<(), Error> {
        self.view(id)?.remove();
        Ok(())
    }

    pub(super) fn project_position(
        &mut self,
        request: ProjectRequest,
        backend: super::Backend,
    ) -> Result<
        (
            MappingObservation,
            ProjectionId,
            Option<crate::basis::pend::Registration>,
        ),
        Error,
    > {
        let context = request.context;
        if self.record(context.nest())?.phase != Phase::Open
            || backend.context_phase(self, context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        let mapping = self.mappings.original(request.mapping)?;
        let relation = mapping.relation();
        if mapping.accepting == 0 {
            return Err(Error::Shut);
        }
        let mut peer = mapping.first_peer;
        while let Some(id) = peer {
            if id.context() == context {
                return Err(Error::Conflict);
            }
            peer = self
                .secondaries
                .as_mut()
                .expect("retained peer directory")
                .original(id)?
                .next;
        }
        if matches!(backend, super::Backend::Device) && self.context_projection(context)?.is_some()
        {
            // This native device owner has paid for one idle leaf position.
            return Err(Error::Capacity);
        }
        self.allows_new_effect(relation.range)?;
        relation
            .placement
            .check(self, context.nest(), relation.range)?;
        let span = match relation.placement {
            Placement::Reserved(id) => self.spans.authorization(id)?,
            Placement::Standalone => None,
        };
        let id = self
            .secondaries
            .as_ref()
            .ok_or(Error::Capacity)?
            .prepare(request.mapping, context)?;
        Ok((relation, id, span))
    }
}

impl Editor<'_, '_, '_> {
    pub(in super::super) unsafe fn project(
        &mut self,
        request: ProjectRequest,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        if self.binding.context() != request.context || self.root.installed().is_none() {
            return Err(Error::Scope);
        }
        if self.work.prepared.is_some()
            || self.work.active.is_some()
            || self.root.has_pending_edit()
        {
            return Err(Error::Busy);
        }
        let binding = self.binding;
        let (input, leaf) = projection_input(receiver, access).map_err(Error::Cell)?;
        let (relation, _, span) = binding
            .state()
            .acquire(|state| state.project_position(request, super::Backend::InstalledCpu))??;
        if input.rights() != request.rights
            || input.region() != relation.target
            || !self
                .root
                .admits_span(relation.range, mode)
                .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let physical = input.physical();
        let mut space =
            TurnWorkspace::<{ 4 + HOLDING_TURNS + crate::basis::pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        request.permit.plan(&mut plan).map_err(Error::Pend)?;
        input.plan(&mut plan);
        if let Some(span) = span {
            span.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        self.work.prepared = Some(
            self.root
                .prepare_translation(
                    relation.range.start(),
                    physical.start(),
                    physical.length(),
                    leaf,
                    mode,
                )
                .map_err(Error::Table)?,
        );
        let result = plan
            .acquire(mode, |held| {
                if !request
                    .permit
                    .resolve(held)
                    .map_err(Error::Pend)?
                    .admits_project(request.context)
                {
                    return Err(Error::Scope);
                }
                let state = held.access(binding.state()).expect("original Nest");
                let (current, id, current_span) =
                    state.project_position(request, super::Backend::InstalledCpu)?;
                if current_span != span {
                    return Err(Error::Busy);
                }
                let native = state.active_context(request.context)?.1;
                let translation = self
                    .work
                    .prepared
                    .as_ref()
                    .expect("original prepared translation");
                if !native.is_current()
                    || current != relation
                    || input.region() != current.target
                    || translation.range() != current.range
                    || translation.physical() != physical
                    || translation.access() != leaf
                    || translation.phase()
                        != crate::metal::memory::mmu::internal::TranslationPhase::Prepared
                {
                    return Err(Error::Scope);
                }
                let audience = state.cpu_audience(request.context, input.audience)?;
                let branch = request
                    .permit
                    .prepare_use(held, id.target())
                    .map_err(Error::Pend)?;
                // ContextPermit and NestReserve have distinct typed branches.
                // Preflight both registrations before consuming the Cell input.
                let span_use = span
                    .map(|span| span.prepare_use(held, id.target()))
                    .transpose()
                    .map_err(Error::Pend)?;
                let accepted = input
                    .accept(held, id.consumer(), audience)
                    .map_err(Error::Cell)?;
                let registration = branch.publish(held);
                let span_registration = span_use.map(|prepared| prepared.publish(held));
                let projection = Projection::installing(
                    input.rights(),
                    accepted,
                    Some(registration),
                    self.work
                        .prepared
                        .take()
                        .expect("accepted native preparation"),
                );
                let state = held.access(binding.state()).expect("original Nest");
                state.publish_secondary(id, projection, span_registration);
                Ok(id)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}

impl State {
    pub(super) fn publish_secondary(
        &mut self,
        id: ProjectionId,
        projection: Projection,
        span: Option<crate::basis::pend::Registration>,
    ) {
        let mapping = self
            .mappings
            .original(id.mapping())
            .expect("original Mapping");
        let next = mapping.first_peer.replace(id);
        mapping.accepting += 1;
        mapping.retained += 1;
        *self.view_count(id.context()).expect("original Context") += 1;
        let context_next = self.context_head(id.context()).replace(id);
        self.secondaries
            .as_mut()
            .expect("original directory")
            .publish(id, projection, next, context_next, span);
    }
}
