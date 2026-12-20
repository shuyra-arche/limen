//! Exact Flat source selection and joint logical recovery publication.
use limen_treaty::model::{NestAddress, NestRange};
use {
    crate::{
        basis::{
            hold::RecoveryWindow,
            mapping::{DeckId, DeckPermit, Error, MemoId, SpanId, ViewId},
            material::grip,
            pager::{RecoveryAttempt, RecoveryDecision, RecoveryInput},
            pend::{HoldingAccess, Registration},
        },
        utils::sync::treaty::{TurnAccess, TurnPlan},
    },
    metal::memory::mmu::treaty::Privilege,
};

/// A retry discovers the original request before touching a new receiver.
/// Only this module can assemble a new resolution. The native owner still
/// rechecks it inside the same Turn that adopts the prepared access.
pub(crate) struct Resolution {
    binding: DeckId,
    source: RecoveryWindow,
    attempt: RecoveryAttempt,
    span: SpanId,
    grant: Registration,
    input: RecoveryInput,
    existing: Option<MemoId>,
    privilege: Privilege,
    permit: HoldingAccess<DeckPermit>,
}

impl Resolution {
    pub(crate) fn resolve(
        binding: DeckId,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static grip::Palm,
        permit: HoldingAccess<DeckPermit>,
        apply: impl FnOnce(&Self, &grip::Hint, NestAddress) -> Result<ViewId, Error>,
    ) -> Result<ViewId, Error> {
        let (terms, decision, grant) = binding
            .state()
            .acquire(|s| s.pager.request_snapshot(attempt))??;
        if terms.deck != binding {
            return Err(Error::Scope);
        }
        match decision {
            RecoveryDecision::Published {
                input: prior, view, ..
            } if prior == input => return Ok(view),
            RecoveryDecision::Published { .. } => return Err(Error::Conflict),
            RecoveryDecision::Cancelled => return Err(Error::Shut),
            RecoveryDecision::Waiting => {}
        }
        let (source, extent, privilege) = binding.state().acquire(|state| {
            let (source, extent, privilege) = state.checked_recovery_extent(terms)?;
            Ok::<_, Error>((source.source, extent, privilege))
        })??;
        let prepared = receiver
            .discover_access(input.access)
            .map_err(Error::Cell)?;
        let existing = binding
            .state()
            .acquire(|state| state.memo_at(binding.nest(), extent.range.start()))?;
        let work = Self {
            binding,
            existing,
            source,
            attempt,
            span: terms.span,
            grant: grant.ok_or(Error::Shut)?,
            input,
            privilege,
            permit,
        };
        apply(&work, &prepared, extent.range.start())
    }

    pub(crate) fn span(&self) -> SpanId {
        self.span
    }

    pub(crate) fn existing(&self) -> Option<MemoId> {
        self.existing
    }

    pub(crate) fn permit(&self) -> HoldingAccess<DeckPermit> {
        self.permit
    }

    pub(crate) fn privilege(&self) -> Privilege {
        self.privilege
    }

    pub(crate) fn plan_grant(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.grant.plan_admission(plan).map_err(Error::Pend)
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan).map_err(Error::Flat)?;
        self.plan_grant(plan)?;
        self.permit.plan(plan).map_err(Error::Pend)
    }

    pub(crate) fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        target: NestRange,
        access: &grip::Hint,
    ) -> Result<(), Error> {
        let ctx = self.binding;
        let region = access.slice();
        let permit = self.permit.resolve(held).map_err(Error::Pend)?;
        if !permit.admits_project(ctx) || !permit.admits_recovery(ctx) {
            return Err(Error::Scope);
        }
        self.grant.check_admission(held).map_err(Error::Pend)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let recovery = &state.pager;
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

    pub(crate) fn record(&self, held: &mut TurnAccess<'_>, view: ViewId, revision: u64) {
        held.access(self.binding.state())
            .expect("original Nest")
            .publish_recovery_result(self.attempt, self.input, view, revision);
    }
}

impl super::super::State {
    /// Only the Pager can supply a request for a new recovered Memo. A
    /// one-shot resident selection still needs an ordinary reservation.
    pub(in crate::basis::mapping) fn check_mapping_source(
        &self,
        deck: DeckId,
        placement: Option<SpanId>,
        resolution: Option<&Resolution>,
    ) -> Result<(), Error> {
        match (placement, resolution) {
            (None, None) => Ok(()),
            (Some(span), None) if !self.recoverable_span(span)? => Ok(()),
            (Some(span), Some(work))
                if work.binding == deck
                    && work.span == span
                    && work.existing.is_none()
                    && self.recoverable_span(span)? =>
            {
                Ok(())
            }
            _ => Err(Error::Scope),
        }
    }
}
