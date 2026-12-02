//! Observation rechecks the surviving native view. The incoming Cell
//! preparation stays with its original owner when no new view is installed.
use super::super::{
    Error, Nest, NestLocator, RecoveryAttempt, RecoveryDecision,
    recovery::{RecoveryExtent, publication::Publish},
};
use super::{Editor, MappingId, MappingSource, Placement, ProjectionPhase};
use crate::basis::{
    cell::PreparedAccess,
    pend::{HOLDING_TURNS, MAX_DEPTH},
};
use crate::metal::sync::treaty::{TurnMode, TurnWorkspace};

impl Editor<'_, '_, '_> {
    pub(in crate::basis::nest) fn observe_recovery_mapping(
        &self,
        id: super::ProjectionId,
        publish: &Publish,
        input: &PreparedAccess,
        mode: TurnMode,
    ) -> Result<super::ProjectionId, Error> {
        let qualification = self.binding.qualification()?;
        let binding = self.binding.nest;
        let mapping = id.mapping();
        let admission = binding.projection_admission(id)?;
        let mut workspace = TurnWorkspace::<{ 13 + HOLDING_TURNS + 3 * MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        input.plan(&mut plan);
        admission.plan(&mut plan)?;
        publish.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            let state = held.access(binding.state()).expect("original Nest");
            let m = state.mappings.original(mapping)?;
            let (target, range) = (m.target, m.range);
            if !m.admits_project()
                || m.placement != Placement::Reserved(publish.original.terms.span)
                || target != input.region()
            {
                return Err(Error::Conflict);
            }
            state.allows_new_effect(range)?;
            let span = state.spans.observe(publish.original.terms.span)?.range;
            let audience = state.cpu_audience(self.binding.context(), input.audience)?;
            input.check_prepared(held, audience).map_err(Error::Cell)?;
            publish.validate(held, span, range, target)?;
            binding.require_processor(held, id.context())?;
            let revision = admission.with_view(binding, held, qualification, |view, _| {
                if view.projection.phase() != ProjectionPhase::Active
                    || !view.projection.rights.covers(publish.rights)
                {
                    return Err(Error::Shut);
                }
                Ok(view.projection.revision)
            })?;
            publish.record(held, id, revision);
            Ok(id)
        })?
    }
}

impl Nest {
    pub(super) fn plan_recovery_view(
        &self,
        id: super::ProjectionId,
        plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        let source = self.state.acquire(|s| s.view_source(id))??;
        source.plan(plan).map_err(Error::Flat)
    }
    /// Ready is a current joint observation of the original installed view.
    /// An old successful publication can still be read after Ready is lost.
    pub fn recovery_ready(
        &'static self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
    ) -> Result<bool, Error> {
        Ok(self
            .with_recovery_ready::<{ 6 + 3 * MAX_DEPTH }, _>(attempt, mode, |_| (), |_| ())?
            .is_some())
    }

    /// Commit a dependent admission while the exact projection, source and
    /// request grants are still protected by their original owners.
    pub(crate) fn with_recovery_ready<'object, const N: usize, R>(
        &'static self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
        join: impl FnOnce(&mut crate::metal::sync::treaty::TurnPlan<'object, '_>),
        commit: impl FnOnce(&mut crate::metal::sync::treaty::TurnAccess<'_>) -> R,
    ) -> Result<Option<R>, Error> {
        let r = self.state.acquire(|s| s.request(attempt).copied())??;
        let RecoveryDecision::Published {
            input,
            projection: id,
            revision,
        } = r.decision
        else {
            return Ok(None);
        };
        let Some(grant) = r.grant else {
            return Ok(None);
        };
        let binding = NestLocator::new(self, r.terms.context.nest());
        let mapping = id.mapping();
        let admission = match binding.projection_admission(id) {
            Ok(a) => a,
            Err(Error::Gone) => return Ok(None),
            Err(e) => return Err(e),
        };
        let qualification = match self
            .state
            .acquire(|state| state.cpu_qualification(id.context()))?
        {
            Ok(qualification) => qualification,
            Err(Error::Gone) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut space = TurnWorkspace::<{ N }>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        join(&mut plan);
        admission.plan(&mut plan)?;
        grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        let result = plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            match grant.check_admission(held) {
                Ok(()) => {}
                Err(crate::basis::pend::Error::Revoked) => return Ok(None),
                Err(e) => return Err(Error::Pend(e)),
            }
            let state = held.access(binding.state()).expect("original Nest");
            let current = state.request(attempt)?;
            if current.decision != r.decision || current.grant != Some(grant) {
                return Ok(None);
            }
            let (source, extent) = state.checked_recovery_extent(r.terms)?;
            let m = state.mappings.original(mapping)?;
            if !m.admits_project()
                || m.placement != Placement::Reserved(r.terms.span)
                || m.range != extent.range
            {
                return Ok(None);
            }
            let target = m.target;
            source
                .source
                .check_resident(held, extent.offset, target, input.held, input.publication)
                .map_err(Error::Flat)?;
            binding.require_processor(held, id.context())?;
            let ready = admission.with_view(binding, held, qualification, |view, _| {
                Ok(view.projection.revision == revision
                    && view.projection.phase() == ProjectionPhase::Active
                    && view.projection.rights.covers(r.terms.access))
            })?;
            Ok(ready.then(|| commit(held)))
        })?;
        match result {
            Err(
                Error::Shut
                | Error::Gone
                | Error::Flat(
                    crate::basis::flat::Error::Scope
                    | crate::basis::flat::Error::Shut
                    | crate::basis::flat::Error::Gone
                    | crate::basis::flat::Error::Pend(
                        crate::basis::pend::Error::Revoked | crate::basis::pend::Error::Exhausted,
                    ),
                ),
            ) => Ok(None),
            other => other,
        }
    }
}

impl super::super::State {
    fn view_source(
        &mut self,
        id: super::ProjectionId,
    ) -> Result<crate::basis::flat::BoundSource, Error> {
        let placement = self.view(id)?.placement;
        Ok(self
            .placement_source(placement)?
            .ok_or(Error::State)?
            .source)
    }
    pub(in crate::basis::nest) fn content_origin(
        &self,
        mapping: MappingId,
    ) -> Option<(
        crate::basis::flat::HeldAt,
        crate::basis::flat::ContentPublication,
    )> {
        self.requests.iter().find_map(|e| {
            e.origin
                .filter(|v| v.0 == mapping)
                .map(|(_, at, publication)| (at, publication))
        })
    }
}
impl NestLocator {
    pub(super) fn check_recovery_view(
        self,
        id: super::ProjectionId,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<bool, Error> {
        let source = held
            .access(self.state())
            .expect("original Nest")
            .view_source(id)?;
        self.recovery_content(id.mapping(), source, held)
    }

    pub(super) fn recovery_content(
        self,
        id: MappingId,
        source: crate::basis::flat::BoundSource,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<bool, Error> {
        let state = held.access(self.state()).expect("original Nest");
        let (at, publication) = state.content_origin(id).ok_or(Error::State)?;
        let map = state.mappings.original(id)?;
        let Placement::Reserved(span) = map.placement else {
            return Err(Error::State);
        };
        let (range, target) = (map.range, map.target);
        let interval = state.spans.observe(span)?.range;
        use crate::basis::{flat, pend};
        let extent = RecoveryExtent::resolve(interval, range.start(), source)?;
        if range != extent.range {
            return Ok(false);
        }
        match source.check_resident(held, extent.offset, target, at, publication) {
            Ok(()) => Ok(true),
            Err(
                flat::Error::Scope
                | flat::Error::Gone
                | flat::Error::Shut
                | flat::Error::Pend(pend::Error::Revoked | pend::Error::Exhausted),
            ) => Ok(false),
            Err(e) => Err(Error::Flat(e)),
        }
    }
}

#[cfg(target_arch = "riscv64")]
impl super::super::State {
    pub(in crate::basis::nest) fn check_fault_position(
        &mut self,
        terms: super::super::RecoveryAddress,
        range: limen_treaty::model::NestRange,
    ) -> Result<(), Error> {
        self.allows_new_effect(range)?;
        if let Some(mapping) = self.mappings.at(terms.address) {
            if mapping.placement != super::super::Placement::Reserved(terms.span)
                || mapping.range != range
                || !self.mappings.original(mapping.id)?.admits_project()
                || self.at_endpoints(mapping.id, terms.context)?.is_some()
            {
                return Err(Error::Shut);
            }
        }
        Ok(())
    }
}
