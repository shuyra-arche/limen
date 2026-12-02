//! The original attempt receives its decision in the same Turn as Map.
use super::{request::Request, *};
use crate::basis::{
    cell::{AccessPreparation, CellRegion},
    nest::{ContextPermit, ContextRef, MappingId, MappingSource, Placement, ProjectionId},
    pend::{MAX_DEPTH, Registration},
};
use crate::metal::sync::treaty::{TurnAccess, TurnPlan};
use limen_treaty::model::{ByteLength, InternalAddress};

pub(crate) struct Publish {
    binding: ContextRef,
    source: BoundSource,
    pub(in crate::basis::nest) original: Request,
    grant: Registration,
    input: RecoveryInput,
    existing: Option<MappingId>,
    pub(in crate::basis::nest) rights: Rights,
    pub(in crate::basis::nest) permit: HoldingAccess<ContextPermit>,
}

impl MappingSource for Publish {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan).map_err(Error::Flat)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)?;
        self.permit.plan(plan).map_err(Error::Pend)
    }
    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        region: CellRegion,
    ) -> Result<(), Error> {
        let ctx = self.original.terms.context;
        let permit = self.permit.resolve(held).map_err(Error::Pend)?;
        if !permit.admits_project(ctx) || !permit.admits_recovery(ctx) {
            return Err(Error::Scope);
        }
        self.grant.check_admission(held).map_err(Error::Pend)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let request = *state.request(self.original.attempt)?;
        if request.decision != RecoveryDecision::Waiting || request.grant != Some(self.grant) {
            return Err(Error::State);
        }
        let source = state.check_recovery_address(request.terms)?;
        if let Some(mapping) = self.existing {
            if state.content_origin(mapping) != Some((self.input.held, self.input.publication)) {
                return Err(Error::Conflict);
            }
        } else if state.requests.iter().all(|r| r.origin.is_some()) {
            return Err(Error::Capacity);
        }

        if !source.ceiling.covers(self.rights)
            || !self.rights.covers(request.terms.access)
            || !target.covers(
                request
                    .terms
                    .address
                    .range(ByteLength::new(1))
                    .ok_or(Error::Scope)?
                    .into(),
            )
        {
            return Err(Error::Scope);
        }
        let selected =
            crate::basis::nest::relative_source_range(span, target, self.source.granule())?;
        self.source
            .check_resident(
                held,
                span.length(),
                selected,
                region,
                self.input.held,
                self.input.publication,
            )
            .map_err(Error::Flat)
    }
}

impl Publish {
    pub(in crate::basis::nest) fn record(
        &self,
        held: &mut TurnAccess<'_>,
        projection: ProjectionId,
        revision: u64,
    ) {
        if self.existing.is_none() {
            let state = held.access(self.binding.state()).expect("original Nest");
            state
                .requests
                .iter_mut()
                .find(|e| e.origin.is_none())
                .expect("prepaid mapping origin")
                .origin = Some((
                projection.mapping(),
                self.input.held,
                self.input.publication,
            ));
        }
        let r = held
            .access(self.binding.state())
            .expect("original Nest")
            .request(self.original.attempt)
            .expect("original attempt");
        r.decision = RecoveryDecision::Published {
            input: self.input,
            projection,
            revision,
        };
    }
}

impl NestWorker<'_, '_> {
    /// Commit a current Resident page under its original request. An exact
    /// replay reads the retained result even after the native mapping retires.
    ///
    /// # Safety
    /// Satisfy the original local translation and execution contract of Map.
    pub unsafe fn publish_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static AccessPreparation,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        unsafe {
            self.projection_editor()
                .publish_recovery(attempt, input, receiver, permit, mode)
        }
    }
}
impl super::super::mapping::Editor<'_, '_, '_> {
    pub(in crate::basis::nest) unsafe fn publish_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static AccessPreparation,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        let binding = self.binding;
        let original = binding.state().acquire(|s| s.request(attempt).copied())??;
        if original.terms.context != binding.context() {
            return Err(Error::Scope);
        }
        match original.decision {
            RecoveryDecision::Published {
                input: prior,
                projection,
                ..
            } if prior == input => return Ok(projection),
            RecoveryDecision::Published { .. } => return Err(Error::Conflict),
            RecoveryDecision::Cancelled => return Err(Error::Shut),
            RecoveryDecision::Waiting => {}
        }
        let source = binding
            .state()
            .acquire(|s| s.check_recovery_address(original.terms))??;
        let prepared = receiver.discover(input.access).map_err(Error::Cell)?;
        let address =
            InternalAddress::new(original.terms.address.get() & !(super::super::PAGE_BYTES - 1));
        let existing = binding
            .state()
            .acquire(|state| state.mappings.at(address.into()).map(|m| m.id))?;
        let work = Publish {
            binding,
            existing,
            source: source.source,
            original,
            grant: original.grant.ok_or(Error::Shut)?,
            input,
            rights: prepared.rights(),
            permit,
        };
        if let Some(existing) = existing {
            let view = binding
                .state()
                .acquire(|state| state.at_endpoints(existing, binding.context()))??;
            if let Some(view) = view {
                return self.observe_recovery_mapping(view, &work, &prepared, mode);
            }
            let project = super::super::ProjectRequest {
                mapping: existing,
                context: binding.context(),
                rights: work.rights,
                permit,
            };
            return unsafe {
                self.project_checked(project, receiver, input.access, Some(&work), mode)
            };
        }
        let candidate = self.map_input(
            Placement::Reserved(original.terms.span),
            address,
            receiver,
            input.access,
            true,
            mode,
        )?;
        let mut workspace = crate::metal::sync::treaty::TurnWorkspace::<
            { 7 + 2 * MAX_DEPTH + HOLDING_TURNS },
        >::new();
        let mut plan = workspace.plan();
        self.stage_map(&candidate, Some(&work), &mut plan, mode)?;
        let result = plan
            .acquire(mode, |held| {
                let projection = self.publish_map(held, &candidate, Some(&work), Some(permit))?;
                work.record(held, projection, 1);
                Ok(projection)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}

impl NestWorker<'_, '_> {
    pub fn retract_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        mapping: MappingId,
    ) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            let r = state.request(attempt)?;
            if r.terms.context.nest() != self.id()
                || !matches!(r.decision,RecoveryDecision::Published{projection,..} if projection.mapping()==mapping)
            {
                return Err(Error::Scope);
            }
            match state.mappings.close(mapping) {
                Err(Error::Gone) => Ok(()),
                result => result,
            }
        })?
    }
}
