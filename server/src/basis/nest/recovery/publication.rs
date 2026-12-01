//! The original attempt receives its decision in the same Turn as Map.
use super::{request::Request, *};
use crate::basis::{
    cell::{AccessPreparation, CellRegion},
    nest::{Binding, ContextPermit, MappingId, MappingSource, Placement},
    pend::{MAX_DEPTH, Registration},
};
use crate::metal::sync::treaty::{TurnAccess, TurnPlan};
use limen_treaty::model::{ByteLength, InternalAddress};

pub(crate) struct Publish {
    binding: Binding,
    source: BoundSource,
    pub(in crate::basis::nest) original: Request,
    grant: Registration,
    input: RecoveryInput,
    existing: Option<MappingId>,
    pub(in crate::basis::nest) rights: Rights,
    pub(in crate::basis::nest) permit: HoldingAccess<ContextPermit>,
}

impl MappingSource for Publish {
    fn recovery_publish(&self) -> Option<&Self> {
        Some(self)
    }
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan).map_err(Error::Flat)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)?;
        self.permit.plan(plan).map_err(Error::Pend)
    }
    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: InternalRange,
        target: InternalRange,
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
                    .ok_or(Error::Scope)?,
            )
        {
            return Err(Error::Scope);
        }
        self.source
            .check_resident(
                held,
                span,
                target,
                region,
                self.input.held,
                self.input.publication,
            )
            .map_err(Error::Flat)
    }
}

impl Publish {
    pub(in crate::basis::nest) fn record(&self, held: &mut TurnAccess<'_>, mapping: MappingId) {
        if self.existing.is_none() {
            let state = held.access(self.binding.state()).expect("original Nest");
            state
                .requests
                .iter_mut()
                .find(|e| e.origin.is_none())
                .expect("prepaid mapping origin")
                .origin = Some((mapping, self.input.held, self.input.publication));
        }
        let r = held
            .access(self.binding.state())
            .expect("original Nest")
            .request(self.original.attempt)
            .expect("original attempt");
        r.decision = RecoveryDecision::Published {
            input: self.input,
            mapping,
        };
    }
}

impl LocalNest<'_, '_> {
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
    ) -> Result<MappingId, Error> {
        let binding = self.binding;
        let original = binding.state().acquire(|s| s.request(attempt).copied())??;
        if original.terms.context != self.context() {
            return Err(Error::Scope);
        }
        match original.decision {
            RecoveryDecision::Published {
                input: prior,
                mapping,
            } if prior == input => return Ok(mapping),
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
        let existing = self.mapping_at(address)?.map(|m| m.id);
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
            return self.observe_recovery_mapping(existing, &work, &prepared, mode);
        }
        unsafe {
            self.map_checked::<{ 7 + 2 * MAX_DEPTH + HOLDING_TURNS }>(
                Placement::Reserved(original.terms.span),
                address,
                receiver,
                input.access,
                Some(&work),
                mode,
            )
        }
    }

    pub fn retract_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        mapping: MappingId,
    ) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            let r = state.request(attempt)?;
            if r.terms.context != self.context()
                || !matches!(r.decision,RecoveryDecision::Published{mapping:id,..} if id==mapping)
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
