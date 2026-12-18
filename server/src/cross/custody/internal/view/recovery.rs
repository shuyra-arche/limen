//! Exact Flat source selection and joint logical recovery publication.
use limen_treaty::model::NestRange;
use {
    crate::{
        basis::{
            cell::UseCandidate,
            flat::RecoveryWindow,
            nest::{
                DeckId, DeckPermit, Error, MemoId, RecoveryAttempt, RecoveryDecision,
                RecoveryInput, SpanId, ViewId,
            },
            pend::{HoldingAccess, Registration},
        },
        utils::sync::treaty::{TurnAccess, TurnPlan},
    },
    metal::memory::mmu::treaty::Privilege,
};

pub(super) struct Publish {
    pub(super) binding: DeckId,
    pub(super) source: RecoveryWindow,
    pub(super) attempt: RecoveryAttempt,
    pub(super) span: SpanId,
    pub(super) grant: Registration,
    pub(super) input: RecoveryInput,
    pub(super) existing: Option<MemoId>,
    pub(super) privilege: Privilege,
    pub(super) permit: HoldingAccess<DeckPermit>,
}

impl Publish {
    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan).map_err(Error::Flat)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)?;
        self.permit.plan(plan).map_err(Error::Pend)
    }

    pub(super) fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        target: NestRange,
        access: &UseCandidate,
    ) -> Result<(), Error> {
        let ctx = self.binding;
        let region = access.slice();
        let permit = self.permit.resolve(held).map_err(Error::Pend)?;
        if !permit.admits_project(ctx) || !permit.admits_recovery(ctx) {
            return Err(Error::Scope);
        }
        self.grant.check_admission(held).map_err(Error::Pend)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let recovery = state.recovery();
        let request = recovery.request(self.attempt)?;
        if request.decision() != RecoveryDecision::Waiting
            || request.grant_locator() != Some(self.grant)
        {
            return Err(Error::State);
        }
        let terms = request.terms();
        if terms.deck != ctx || terms.span != self.span {
            return Err(Error::Scope);
        }
        let (source, extent, privilege) = state.checked_recovery_extent(terms)?;
        let (window, ceiling) = (source.source, source.ceiling);
        let page = window.page(self.input.held, self.input.publication);
        if let Some(memo) = self.existing {
            let range = state.recovery_memo_target(memo, terms.span, region)?;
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
            || access.id() != self.input.access
            || !ceiling.covers(access.rights())
            || !access.rights().covers(terms.access)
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

    pub(super) fn record(&self, held: &mut TurnAccess<'_>, view: ViewId, revision: u64) {
        held.access(self.binding.state())
            .expect("original Nest")
            .publish_recovery_result(self.attempt, self.input, view, revision);
    }
}
