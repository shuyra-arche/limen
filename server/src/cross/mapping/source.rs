//! Exact Flat source selection and joint logical recovery publication.
use crate::{
    basis::{
        cell::{AccessId, AccessPreparation, CellRegion, Rights},
        flat::{BoundSource, ResidentPage},
        nest::{
            ContextPermit, ContextRef, Error, MappingId, MappingSource, Placement, ProjectionId,
            RecoveryDecision, RecoveryInput, SpanId, recovery::request::Request,
        },
        pend::{HoldingAccess, MAX_DEPTH, Registration},
    },
    cross::mapping::internal::Custody,
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};
use limen_treaty::model::{InternalAddress, NestRange};
pub(crate) struct Publish {
    pub(crate) binding: ContextRef,
    pub(crate) source: BoundSource,
    pub(crate) original: Request,
    pub(crate) grant: Registration,
    pub(crate) input: RecoveryInput,
    pub(crate) existing: Option<MappingId>,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<ContextPermit>,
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
        let (source, extent) = state.checked_recovery_extent(request.terms)?;
        if let Some(mapping) = self.existing {
            if state.content_origin(mapping) != Some((self.input.held, self.input.publication)) {
                return Err(Error::Conflict);
            }
        } else if state.requests.iter().all(|r| r.origin.is_some()) {
            return Err(Error::Capacity);
        }

        if !source.ceiling.covers(self.rights)
            || !self.rights.covers(request.terms.access)
            || state.span_observation(request.terms.span)?.range != span
            || target != extent.range
        {
            return Err(Error::Scope);
        }
        self.source
            .check_resident(
                held,
                extent.offset,
                region,
                self.input.held,
                self.input.publication,
            )
            .map_err(Error::Flat)
    }
}

impl Publish {
    pub(crate) fn record(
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

impl MappingSource for ResidentPage<'_> {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan(plan).map_err(Error::Flat)
    }

    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        region: CellRegion,
    ) -> Result<(), Error> {
        if self.granule().get() != crate::metal::memory::mmu::internal::PAGE_BYTES {
            return Err(Error::Scope);
        }
        let selected = crate::basis::nest::relative_source_range(span, target, self.granule())?;
        ResidentPage::validate(self, held, span.length(), selected, region).map_err(Error::Flat)
    }
}

impl Custody<'_, '_> {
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
    ) -> Result<ProjectionId, Error> {
        unsafe {
            self.map_checked::<{ 8 + MAX_DEPTH }>(
                Placement::Reserved(span),
                address,
                receiver,
                access,
                Some(page),
                mode,
            )
        }
    }
}
