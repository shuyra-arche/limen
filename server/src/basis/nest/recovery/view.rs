//! Observation rechecks the surviving native view. The incoming Cell
//! preparation stays with its original owner when no new view is installed.
use super::super::{
    Error, Nest, NestLocator, ProjectionPhase, RecoveryAttempt, RecoveryDecision,
    recovery::RecoveryExtent,
};
use super::super::{MappingId, Placement};
use crate::basis::{
    nest::projection::{PROJECTION_PINS, PROJECTION_TURNS},
    pend::{CHAIN_TURNS, HOLDING_PINS},
};
use crate::metal::sync::treaty::{TurnMode, TurnWorkspace};

impl Nest {
    pub(crate) fn plan_recovery_view(
        &self,
        id: super::super::ProjectionId,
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
            .with_recovery_ready::<{ PROJECTION_TURNS + 1 + CHAIN_TURNS }, _>(
                attempt,
                mode,
                |_| (),
                |_| (),
            )?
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
        let r = self.state.acquire(|s| s.request_snapshot(attempt))??;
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
        let qualification = admission.qualification();
        let mut space = TurnWorkspace::<N>::new();
        let mut pins = [const { None }; PROJECTION_PINS + HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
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
            if current.decision != r.decision || current.grant_locator() != Some(grant) {
                return Ok(None);
            }
            let (source, extent) = state.checked_recovery_extent(r.terms)?;
            let m = state.address.mappings.original(mapping)?;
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
            binding.require_context(held, id.context())?;
            let ready = admission.with_view(binding, held, qualification, |view, _| {
                Ok(view.projection().revision() == revision
                    && view.projection().phase() == ProjectionPhase::Active
                    && view.projection().rights().covers(r.terms.access))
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
    /// Validate the retained address relation before publishing an exact
    /// recovery result against its still-live projection.
    pub(crate) fn recovery_mapping_target(
        &mut self,
        mapping: MappingId,
        span: super::super::SpanId,
        target: crate::basis::cell::CellRegion,
    ) -> Result<
        (
            limen_treaty::model::NestRange,
            limen_treaty::model::NestRange,
        ),
        Error,
    > {
        let original = self.address.mappings.original(mapping)?;
        if !original.admits_project()
            || original.placement != Placement::Reserved(span)
            || original.target != target
        {
            return Err(Error::Conflict);
        }
        let range = original.range;
        self.allows_new_effect(range)?;
        let interval = self.address.spans.observe(span)?.range;
        Ok((range, interval))
    }

    fn view_source(
        &mut self,
        id: super::super::ProjectionId,
    ) -> Result<crate::basis::flat::BoundSource, Error> {
        let placement = self.original_view(id)?.placement;
        Ok(self
            .placement_source(placement)?
            .ok_or(Error::State)?
            .source)
    }
    pub(crate) fn content_origin(
        &self,
        mapping: MappingId,
    ) -> Option<(
        crate::basis::flat::HeldAt,
        crate::basis::flat::ContentPublication,
    )> {
        self.recovery.requests.iter().find_map(|e| {
            e.origin
                .filter(|v| v.0 == mapping)
                .map(|(_, at, publication)| (at, publication))
        })
    }
}
impl NestLocator {
    pub(crate) fn check_recovery_view(
        self,
        id: super::super::ProjectionId,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<bool, Error> {
        let source = held
            .access(self.state())
            .expect("original Nest")
            .view_source(id)?;
        self.recovery_content(id.mapping(), source, held)
    }

    pub(crate) fn recovery_content(
        self,
        id: MappingId,
        source: crate::basis::flat::BoundSource,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<bool, Error> {
        let state = held.access(self.state()).expect("original Nest");
        let (at, publication) = state.content_origin(id).ok_or(Error::State)?;
        let map = state.address.mappings.original(id)?;
        let Placement::Reserved(span) = map.placement else {
            return Err(Error::State);
        };
        let (range, target) = (map.range, map.target);
        let interval = state.address.spans.observe(span)?.range;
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

impl super::super::State {
    pub(crate) fn check_fault_position(
        &mut self,
        terms: super::super::RecoveryAddress,
        range: limen_treaty::model::NestRange,
    ) -> Result<(), Error> {
        self.allows_new_effect(range)?;
        if let Some(mapping) = self.address.mappings.at(terms.address) {
            if mapping.placement != super::super::Placement::Reserved(terms.span)
                || mapping.range != range
                || !self.address.mappings.original(mapping.id)?.admits_project()
                || self.at_endpoints(mapping.id, terms.context)?.is_some()
            {
                return Err(Error::Shut);
            }
        }
        Ok(())
    }
}
