//! Joint projection into an existing address relation.
use super::super::{ContextId, Error, State};
use super::{Editor, MappingObservation, NestWorker, Phase, Placement, cpu_projection_input};
use super::{MappingId, Projection, ProjectionId};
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
    pub(in crate::basis::nest) mapping: MappingId,
    pub(in crate::basis::nest) context: ContextId,
    pub(in crate::basis::nest) rights: crate::basis::cell::Rights,
    pub(in crate::basis::nest) permit: HoldingAccess<ContextPermit>,
}

impl ProjectRequest {
    pub fn context(self) -> ContextId {
        self.context
    }
}

impl NestWorker<'_, '_> {
    /// Apply the same Project registration and native checks on the installed worker.
    ///
    /// # Safety
    /// The caller holds the live CPU root exclusively and preserves its execution
    /// and table-access paths for the entire native update.
    pub unsafe fn project(
        &mut self,
        request: ProjectRequest,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        unsafe {
            self.projection_editor()
                .project(request, receiver, access, mode)
        }
    }
    /// Select the exact address relation, receiving Context and requested rights.
    /// The secondary owner must still pass the final joint authorization.
    pub fn prepare_project(
        &self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        rights: crate::basis::cell::Rights,
    ) -> Result<ProjectRequest, Error> {
        if mapping.nest() != self.id() || context.nest() != self.id() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            mapping,
            context,
            rights,
            permit,
        };
        self.locator.state().acquire(|state| {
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
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.mapping, context)?.is_some() {
            return Err(Error::Conflict);
        }
        if matches!(backend, super::Backend::Device)
            && self.placement_source(relation.placement)?.is_some()
        {
            return Err(Error::Scope);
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
        let id = ProjectionId {
            mapping: request.mapping,
            context,
            position: self.projection_index.prepare()?,
        };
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
        unsafe { self.project_checked(request, receiver, access, None, mode) }
    }
    pub(in super::super) unsafe fn project_checked(
        &mut self,
        request: ProjectRequest,
        receiver: &'static AccessPreparation,
        access: AccessId,
        publish: Option<&super::super::recovery::publication::Publish>,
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
        let qualification = binding.qualification()?;
        let (input, leaf) = cpu_projection_input(receiver, access).map_err(Error::Cell)?;
        let (relation, _, span) = binding
            .state()
            .acquire(|state| state.project_position(request, super::Backend::InstalledCpu))??;
        if input.rights() != request.rights
            || input.region() != relation.target
            || !self
                .root
                .admits_span(super::super::cpu_range(relation.range), mode)
                .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let recovery = binding
            .state()
            .acquire(|s| s.placement_source(relation.placement))??;
        let physical = input.physical();
        let mut space =
            TurnWorkspace::<{ 8 + HOLDING_TURNS + 2 * crate::basis::pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        request.permit.plan(&mut plan).map_err(Error::Pend)?;
        input.plan(&mut plan);
        if let Some(publish) = publish {
            super::MappingSource::plan(publish, &mut plan)?;
        }
        if let Some(r) = recovery {
            r.source.plan(&mut plan).map_err(Error::Flat)?;
        }
        if let Some(span) = span {
            span.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        self.work.prepared = Some(
            self.root
                .prepare_translation(
                    super::super::cpu_range(relation.range).start(),
                    physical.start(),
                    physical.length(),
                    leaf,
                    mode,
                )
                .map_err(Error::Table)?,
        );
        let result = plan
            .acquire(mode, |held| {
                qualification.check_open(held)?;
                if !request
                    .permit
                    .resolve(held)
                    .map_err(Error::Pend)?
                    .admits_project(request.context)
                {
                    return Err(Error::Scope);
                }
                if let Some(r) = recovery {
                    if !binding
                        .nest
                        .recovery_content(request.mapping, r.source, held)?
                    {
                        return Err(Error::Shut);
                    }
                    if !r.ceiling.covers(request.rights)
                        || !request
                            .permit
                            .resolve(held)
                            .map_err(Error::Pend)?
                            .admits_recovery(request.context)
                    {
                        return Err(Error::Scope);
                    }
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
                    || limen_treaty::model::NestRange::from(translation.range()) != current.range
                    || translation.physical() != physical
                    || translation.access() != leaf
                    || translation.phase()
                        != crate::metal::memory::mmu::internal::TranslationPhase::Prepared
                {
                    return Err(Error::Scope);
                }
                let audience = state.cpu_audience(request.context, input.audience)?;
                if let Some(publish) = publish {
                    let super::Placement::Reserved(span) = current.placement else {
                        return Err(Error::Scope);
                    };
                    if span != publish.original.terms.span {
                        return Err(Error::Scope);
                    }
                    let interval = state.spans.observe(span)?.range;
                    super::MappingSource::validate(
                        publish,
                        held,
                        interval,
                        current.range,
                        current.target,
                    )?;
                }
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
                state.link_projection(id, projection, span_registration);
                if let Some(publish) = publish {
                    publish.record(held, id, 1);
                }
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
