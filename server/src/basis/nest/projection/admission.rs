//! Exact live projection admission and complete bounded Context discovery.
use super::{ProjectionId, ProjectionPhase, ProjectionProgress, View};
use crate::{
    basis::{
        cell::{self, AcceptedAccess, AccessId, Rights},
        flat::BoundSource,
        nest::{
            AssociationId, ContextId, ContextPermit, ContextRef, Error, MappingId,
            MappingObservation, Nest, NestLocator, Phase, Placement, ProtectOutcome, Qualification,
            RequesterSlotId, State,
        },
        pend::{CHAIN_TURNS, HOLDING_PINS, HoldingAccess, Registration},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};
use core::ptr;
use limen_treaty::model::PhysicalRange;

/// The trusted address owner selects both endpoints. The receiving Context
/// must still join the original Context branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    pub(crate) mapping: MappingId,
    pub(crate) context: ContextId,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<ContextPermit>,
}

impl ProjectRequest {
    pub fn context(self) -> ContextId {
        self.context
    }
}

pub(crate) type ProjectPosition = (MappingObservation, ProjectionId, Option<Registration>);

impl State {
    pub(crate) fn project_position(
        &mut self,
        request: ProjectRequest,
    ) -> Result<ProjectPosition, Error> {
        let context = request.context;
        if self.record(context.nest())?.phase != Phase::Open
            || self.context_phase(context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        let mapping = self.address.mappings.original(request.mapping)?;
        let relation = mapping.relation();
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.mapping, context)?.is_some() {
            return Err(Error::Conflict);
        }
        self.allows_new_effect(relation.range)?;
        relation
            .placement
            .check(self, context.nest(), relation.range)?;
        let span = match relation.placement {
            Placement::Reserved(id) => self.address.spans.authorization(id)?,
            Placement::Standalone => None,
        };
        let id = self.projection_index.prepare(request.mapping, context)?;
        Ok((relation, id, span))
    }
}

impl Nest {
    pub fn prepare_project(
        &self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        rights: Rights,
    ) -> Result<ProjectRequest, Error> {
        if mapping.nest() != context.nest() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            mapping,
            context,
            rights,
            permit,
        };
        self.state.acquire(|state| {
            state.project_position(request)?;
            Ok(request)
        })?
    }
}

// A view joins its Nest, qualification, physical Cell, and any original
// recovery source. Stable views retain three grant chains; a protection
// wave may retain a fourth. The recovery source owns two founding pins.
pub(crate) const ACTIVE_VIEW_TURNS: usize = 3 + BoundSource::TURNS + 3 * CHAIN_TURNS;
pub(crate) const ACTIVE_VIEW_PINS: usize = BoundSource::PINS + 3 * HOLDING_PINS;
pub(crate) const PROJECTION_TURNS: usize = 3 + BoundSource::TURNS + 4 * CHAIN_TURNS;
pub(crate) const PROJECTION_PINS: usize = BoundSource::PINS + 4 * HOLDING_PINS;

impl NestLocator {
    pub(crate) fn require_context(
        self,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        context: ContextId,
    ) -> Result<(), Error> {
        held.access(self.state())
            .expect("original Nest")
            .context_phase(context)?;
        Ok(())
    }

    // Order each native step claim and each positive completion against the
    // original Cell and the whole continuous grant. A step claimed before a
    // close stays covered by the retained access until native withdrawal.
    pub(crate) fn finish_protect<F: FnOnce()>(
        self,
        id: ProjectionId,
        qualification: &'static Qualification,
        mode: TurnMode,
        check: impl FnOnce(&View<'_>) -> Result<(PhysicalRange, Rights, F), Error>,
    ) -> Result<ProjectionProgress, Error> {
        let admission = self.projection_admission(id)?;
        let completion = self.state().acquire(|state| {
            Ok::<_, Error>(state.refresh_view(id)?.projection.protect_completion(id))
        })??;
        let mut workspace = TurnWorkspace::<{ PROJECTION_TURNS + 1 }>::new();
        let mut pins = [const { None }; PROJECTION_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        admission.plan(&mut plan)?;
        if let Some((_, receiver)) = completion {
            receiver.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(self.state()).expect("original Nest");
            let current = state.refresh_view(id)?.projection.protect_completion(id);
            let key = |(ticket, receiver)| (ticket, ptr::from_ref(receiver));
            if current.map(key) != completion.map(key) {
                return Err(Error::Busy);
            }
            self.require_context(held, id.context())?;
            let (progress, retired) =
                admission.with_view(self, held, qualification, |view, cell| {
                    if view.projection.phase() != ProjectionPhase::Protecting {
                        return Ok((ProjectionProgress::Pending, None));
                    }
                    let (physical, rights, finish_native) = check(&view)?;
                    let retired = view.projection.apply_protection(cell, id, physical, rights)?;
                    finish_native();
                    Ok((ProjectionProgress::Active, retired))
                })?;
            if let Some(original) = retired {
                assert_eq!(progress, ProjectionProgress::Active);
                original
                    .registration()
                    .unregister(held)
                    .expect("original replaced physical registration");
            }
            if progress == ProjectionProgress::Active
                && let Some((ticket, receiver)) = completion
            {
                receiver.complete(held, ticket, ProtectOutcome::Applied(ticket));
            }
            Ok(progress)
        })?
    }

    pub(crate) fn with_projection_gates<R>(
        self,
        id: ProjectionId,
        qualification: &'static Qualification,
        mode: TurnMode,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let original = self.projection_admission(id)?;
        let mut workspace = TurnWorkspace::<PROJECTION_TURNS>::new();
        let mut pins = [const { None }; PROJECTION_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        original.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            original.with_view(self, held, qualification, operation)
        })?
    }

    pub(crate) fn projection_admission(
        self,
        id: ProjectionId,
    ) -> Result<ProjectionAdmission, Error> {
        let (slot, grants, recovery, revision, access, phase, qualification, target) =
            self.state().acquire(|state| {
                let view = state.original_view(id)?;
                let placement = view.placement;
                let projection = view.projection;
                let qualification = projection.qualification;
                let slot = projection.current.access.slot();
                let revision = projection.current.revision;
                let access = projection.current.access.id();
                let phase = projection.phase();
                let target = projection.target().map(|target| {
                    (
                        target.revision,
                        target.rights,
                        target.replacement().map(AcceptedAccess::id),
                    )
                });
                let grants = if phase == ProjectionPhase::Removing {
                    [None; 4]
                } else {
                    state.projection_grants(id)?
                };
                let recovery = match placement {
                    Placement::Reserved(span)
                        if state.address.spans.is_recoverable(span)? =>
                    {
                        Some(self.slot)
                    }
                    _ => None,
                };
                Ok::<_, Error>((
                    slot,
                    grants,
                    recovery,
                    revision,
                    access,
                    phase,
                    qualification,
                    target,
                ))
            })??;
        Ok(ProjectionAdmission {
            id,
            slot,
            grants,
            recovery,
            revision,
            access,
            phase,
            qualification,
            target,
        })
    }
}

/// Discover the original physical and grant Turns once; revalidate their
/// authority together with the caller's other admission and hardware state.
#[derive(Clone, Copy)]
pub(crate) struct ProjectionAdmission {
    id: ProjectionId,
    slot: &'static cell::CellSlot,
    grants: [Option<Registration>; 4],
    recovery: Option<&'static Nest>,
    revision: u64,
    access: AccessId,
    phase: ProjectionPhase,
    qualification: &'static Qualification,
    target: Option<(u64, Rights, Option<AccessId>)>,
}

impl ProjectionAdmission {
    pub(crate) fn qualification(&self) -> &'static Qualification {
        self.qualification
    }

    /// An Active revision has passed its provider's synchronization boundary.
    /// The original gates and declared revision still apply at observation.
    pub(crate) fn accessible(
        &self,
        binding: NestLocator,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        revision: u64,
    ) -> Result<bool, Error> {
        self.join(binding, held, self.qualification, |view, _, open| {
            if !open {
                return Err(Error::Shut);
            }
            let projection = view.projection;
            let current = projection.current.revision == revision;
            let pending = projection
                .target()
                .is_some_and(|target| target.revision == revision);
            match projection.phase() {
                ProjectionPhase::Active if current => Ok(true),
                ProjectionPhase::Installing if current => Ok(false),
                ProjectionPhase::Protecting if current || pending => Ok(false),
                _ => Err(Error::Shut),
            }
        })
    }

    pub(crate) fn plan(
        &self,
        plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        if let Some(nest) = self.recovery {
            nest.plan_recovery_view(self.id, plan)?;
        }
        self.slot.plan(plan);
        for grant in self.grants.into_iter().flatten() {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        Ok(())
    }

    pub(crate) fn source_active(
        &self,
        binding: NestLocator,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        source: crate::basis::nest::RequesterSlotId,
        reservation: Option<crate::basis::nest::AssociationId>,
    ) -> Result<bool, Error> {
        self.with_view(binding, held, qualification, |view, _| {
            if !view.projection.current.access.admits_requester(
                self.id.context(),
                source,
                reservation,
            ) {
                return Err(Error::Scope);
            }
            Ok(view.projection.phase() == ProjectionPhase::Active)
        })
    }

    pub(crate) fn with_view<R>(
        &self,
        binding: NestLocator,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.join(binding, held, qualification, |mut view, cell, open| {
            if !open {
                view.remove();
            }
            operation(view, cell)
        })
    }

    fn join<R>(
        &self,
        binding: NestLocator,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>, bool) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let Self {
            id,
            slot,
            grants,
            recovery,
            ..
        } = *self;
        // The actual owner supplies the original permanent scope and has
        // planned its Turn. A closed scope stops new effects, not settlement.
        if !ptr::eq(qualification, self.qualification) {
            return Err(Error::Scope);
        }
        let scope_open = self.qualification.is_open(held);
        let mut grant_open = match recovery {
            Some(_) => binding.check_recovery_view(id, held)?,
            None => true,
        };
        for grant in grants.into_iter().flatten() {
            match grant.check_admission(held) {
                Ok(()) => (),
                Err(crate::basis::pend::Error::Revoked) => grant_open = false,
                Err(error) => return Err(Error::Pend(error)),
            }
        }
        let (state, mut cell) = slot.together(held, binding.state());
        let parent = state.record(binding.id())?;
        // The original v2 address owner may continue its existing Span while
        // its Context stays Open. General domains acquire no such permission.
        let nest_open = parent.phase == Phase::Open
            || (parent.domain.is_none() && parent.phase == Phase::Shutting);
        let mapping = state.address.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let placement_open = match placement.check(state, binding.id(), range) {
            Ok(()) => true,
            Err(Error::Shut) => false,
            Err(error) => return Err(error),
        };
        let context_open = state.context_phase(id.context())? == Phase::Open;
        let current_grants = state.projection_grants(id)?;
        let current_custody = state.custody_position(id.context())?;
        let mapping = state.original_view(id)?;
        if current_custody != Some(mapping.projection.effect_position().custody)
            || mapping.projection.effect_position().projection != id
            || !ptr::eq(mapping.projection.qualification, self.qualification)
            || mapping.projection.current.revision != self.revision
            || mapping.projection.current.access.id() != self.access
            || mapping.projection.target().map(|target| {
                (
                    target.revision,
                    target.rights,
                    target.replacement().map(AcceptedAccess::id),
                )
            }) != self.target
            || !ptr::eq(mapping.projection.current.access.slot(), self.slot)
            || (self.phase != ProjectionPhase::Removing && current_grants != self.grants)
        {
            return Err(Error::Busy);
        }
        let matches_scope =
            |access: &AcceptedAccess| access.matches_scope(id.context(), qualification.id());
        if !matches_scope(&mapping.projection.current.access)
            || mapping
                .projection
                .target()
                .and_then(|target| target.replacement())
                .is_some_and(|access| !matches_scope(access))
        {
            return Err(Error::Scope);
        }
        let open = scope_open
            && context_open
            && grant_open
            && nest_open
            && placement_open
            && mapping.mapping_open()
            && mapping
                .projection
                .current
                .access
                .admission_open(&cell)
                .map_err(Error::Cell)?;
        operation(mapping, &mut cell, open)
    }
}

/// Unit publication uses the current three-view supervisor profile.
/// Other source admissions supply their actual prepaid projection bound.
pub(crate) const UNIT_VIEW_LIMIT: usize = 3;

/// Bounded discovery, not an authority or a second projection directory.
pub(crate) struct ContextViews<const N: usize> {
    projections: [Option<ProjectionAdmission>; N],
    qualification: &'static Qualification,
}

impl ContextRef {
    pub(crate) fn unit_views(
        self,
        qualification: &'static Qualification,
    ) -> Result<ContextViews<UNIT_VIEW_LIMIT>, Error> {
        self.context_views(qualification)
    }

    pub(crate) fn context_views<const N: usize>(
        self,
        qualification: &'static Qualification,
    ) -> Result<ContextViews<N>, Error> {
        let (count, mut next) = self.state().acquire(|state| {
            Ok::<_, Error>((
                state.projection_count(self.context())?,
                state.context_projection(self.context())?,
            ))
        })??;
        if count > N {
            return Err(Error::Capacity);
        }
        let mut views = ContextViews {
            projections: [None; N],
            qualification,
        };
        for entry in &mut views.projections {
            let Some(id) = next else {
                break;
            };
            *entry = Some(self.nest.projection_admission(id)?);
            next = self
                .state()
                .acquire(|state| state.next_context_projection_link(id))??;
        }
        if next.is_some() {
            return Err(Error::Capacity);
        }
        if views.projections.iter().flatten().count() != count {
            return Err(Error::Busy);
        }
        Ok(views)
    }
}

impl<const N: usize> ContextViews<N> {
    pub(crate) fn plan(
        &self,
        plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        for view in self.projections.iter().flatten() {
            // A nonactive snapshot cannot admit a new subject. Do not
            // budget its pending protection paths as stable views, but leave
            // the rejection to the protected logical check below.
            if view.phase == ProjectionPhase::Active {
                view.plan(plan)?;
            }
        }
        Ok(())
    }

    fn check_set(&self, binding: ContextRef, state: &mut State) -> Result<(), Error> {
        if state.projection_count(binding.context())? != self.projections.iter().flatten().count() {
            return Err(Error::Busy);
        }
        let mut next = state.context_projection(binding.context())?;
        for candidate in self.projections.iter().flatten() {
            if next != Some(candidate.id) {
                return Err(Error::Busy);
            }
            let view = &state.projection_index.original(candidate.id)?.projection;
            if candidate.phase != ProjectionPhase::Active || view.phase() != candidate.phase {
                return Err(Error::Busy);
            }
            if view.current.revision != candidate.revision
                || view.current.access.id() != candidate.access
                || !ptr::eq(view.current.access.slot(), candidate.slot)
                || !ptr::eq(view.qualification, candidate.qualification)
                || view.target().map(|target| {
                    (
                        target.revision,
                        target.rights,
                        target.replacement().map(AcceptedAccess::id),
                    )
                }) != candidate.target
                || state.projection_grants(candidate.id)? != candidate.grants
            {
                return Err(Error::Busy);
            }
            next = state.next_context_projection_link(candidate.id)?;
        }
        if next.is_some() {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// The current shared-root provider admits only stable views and open
    /// source selections. Every admitted software subject must fit both
    /// physical audiences; the original member directory is read in this Turn.
    pub(crate) fn validate_shared(
        &self,
        binding: ContextRef,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        self.check_set(binding, state)?;
        state.check_shared_dispatch(binding.context())?;
        for candidate in self.projections.iter().flatten() {
            let audiences =
                candidate.with_view(binding.nest, held, self.qualification, |view, _| {
                    if view.projection.phase() != ProjectionPhase::Active {
                        return Err(Error::Shut);
                    }
                    Ok(view.projection.current.access.audiences())
                })?;
            let state = held.access(binding.state()).expect("original Nest");
            for audience in audiences {
                let required =
                    state.source_audience(binding.context(), self.qualification, audience)?;
                if !audience.covers(required) {
                    return Err(Error::Scope);
                }
            }
        }
        Ok(())
    }

    /// The current independent native root has at most one leaf position.
    /// Bind must match the entire logical set, not just a supplied projection.
    pub(crate) fn validate_single_source(
        &self,
        binding: ContextRef,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        expected: Option<ProjectionId>,
        association: crate::basis::nest::AssociationId,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        self.check_set(binding, state)?;
        if state.context_unit_count(binding.context())? != 0 {
            return Err(Error::Scope);
        }
        let mut candidates = self.projections.iter().flatten();
        match (expected, candidates.next()) {
            (None, None) => Ok(()),
            (Some(id), Some(candidate)) if id == candidate.id && candidates.next().is_none() => {
                if !candidate.source_active(
                    binding.nest,
                    held,
                    self.qualification,
                    association.source(),
                    Some(association),
                )? {
                    return Err(Error::Shut);
                }
                Ok(())
            }
            // A requested binding that does not match the existing leaf
            // set is a native/logical state mismatch, not a different grant.
            _ => Err(Error::State),
        }
    }

    pub(crate) fn validate(
        &self,
        binding: ContextRef,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        unit: crate::basis::unit::UnitId,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        if state.projection_count(binding.context())? != self.projections.iter().flatten().count() {
            return Err(Error::Busy);
        }
        for view in self.projections.iter().flatten() {
            binding.nest.require_context(held, binding.context())?;
            if view.phase != ProjectionPhase::Active {
                // No physical path for this snapshot was planned. Under
                // the original Nest, distinguish a stable refusal from a
                // revision which requires rediscovery before admission.
                let state = held.access(binding.state()).expect("original Nest");
                let current = state.original_view(view.id)?.projection.phase();
                return Err(if current == ProjectionPhase::Active {
                    Error::Busy
                } else {
                    Error::Shut
                });
            }
            view.with_view(binding.nest, held, self.qualification, |record, _| {
                if record.projection.phase() != ProjectionPhase::Active {
                    return Err(Error::Shut);
                }
                if !record.projection.current.access.admits_unit(
                    binding.context(),
                    self.qualification.id(),
                    unit,
                ) {
                    return Err(Error::Scope);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
