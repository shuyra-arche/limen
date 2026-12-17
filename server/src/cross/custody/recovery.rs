//! Exact Flat source selection and joint logical recovery publication.
use {
    crate::{
        basis::{
            cell::{Rights, Slice, UseId, UseReceiver},
            flat::{RecoveryWindow, ResidentPage},
            nest::{
                DeckLocator, DeckPermit, Error, MemoId, MemoSource, Placement, RecoveryAttempt,
                RecoveryDecision, RecoveryInput, SpanId, ViewId,
            },
            pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, Registration},
        },
        cross::custody::internal::Custody,
        utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
    },
    metal::memory::mmu::treaty::Privilege,
};
use {limen_treaty::model::NestRange, metal::model::InternalAddress};
pub(crate) struct Publish {
    pub(crate) binding: DeckLocator,
    pub(crate) source: RecoveryWindow,
    pub(crate) attempt: RecoveryAttempt,
    pub(crate) span: SpanId,
    pub(crate) grant: Registration,
    pub(crate) input: RecoveryInput,
    pub(crate) existing: Option<MemoId>,
    pub(crate) rights: Rights,
    pub(crate) privilege: Privilege,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl MemoSource for Publish {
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
        region: Slice,
    ) -> Result<(), Error> {
        let ctx = self.binding.deck();
        let permit = self.permit.resolve(held).map_err(Error::Pend)?;
        if !permit.admits_project(ctx) || !permit.admits_recovery(ctx) {
            return Err(Error::Scope);
        }
        self.grant.check_admission(held).map_err(Error::Pend)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let recovery = state.recovery();
        let request = recovery.request(self.attempt)?;
        if request.decision != RecoveryDecision::Waiting
            || request.grant_locator() != Some(self.grant)
        {
            return Err(Error::State);
        }
        let terms = request.terms;
        if terms.deck != ctx || terms.span != self.span {
            return Err(Error::Scope);
        }
        let (source, extent) = state.checked_recovery_extent(terms)?;
        let (window, privilege, ceiling) = (source.source, source.privilege(ctx)?, source.ceiling);
        let page = window.page(self.input.held, self.input.publication);
        let interval = state.address().span_observation(terms.span)?.range;
        if let Some(memo) = self.existing {
            let (range, _) = state.recovery_memo_target(memo, terms.span, region)?;
            if range != extent.range
                || !page
                    .matches(held, extent.offset, region)
                    .map_err(Error::Flat)?
            {
                return Err(Error::Conflict);
            }
        } else if !recovery.has_memo_capacity() {
            return Err(Error::Capacity);
        }

        if privilege != self.privilege
            || !ceiling.covers(self.rights)
            || !self.rights.covers(terms.access)
            || interval != span
            || target != extent.range
        {
            return Err(Error::Scope);
        }
        if self.existing.is_some() {
            window.validate(held)
        } else {
            page.validate_page(held, extent.offset, region)
        }
        .map_err(Error::Flat)
    }
}

impl Publish {
    pub(crate) fn record(&self, held: &mut TurnAccess<'_>, view: ViewId, revision: u64) {
        held.access(self.binding.state())
            .expect("original Nest")
            .publish_recovery_result(self.attempt, self.input, view, revision);
    }
}

impl MemoSource for ResidentPage<'_> {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan(plan).map_err(Error::Flat)
    }

    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        region: Slice,
    ) -> Result<(), Error> {
        let coordinates = self.coordinates();
        let size = coordinates.granule.get();
        if size != metal::memory::mmu::internal::PAGE_BYTES
            || !span.covers(target)
            || !span.start().get().is_multiple_of(size)
        {
            return Err(Error::Scope);
        }
        let selected = coordinates
            .locate(span, target.start())
            .filter(|page| page.range == target)
            .ok_or(Error::Flat(crate::basis::flat::Error::Scope))?;
        self.validate_page(held, selected.offset, region)
            .map_err(Error::Flat)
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
        receiver: &'static UseReceiver,
        access: UseId,
        page: &ResidentPage<'_>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe {
            self.map_checked::<
                { 5 + RecoveryWindow::TURNS + CHAIN_TURNS + HOLDING_TURNS },
                { RecoveryWindow::PINS + 2 * HOLDING_PINS },
            >(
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
