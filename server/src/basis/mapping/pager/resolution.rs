//! Exact Flat source selection and joint logical recovery publication.
use limen_treaty::model::{NestAddress, NestRange};
use {
    crate::{
        basis::{
            hold::RecoveryWindow,
            mapping::{
                DeckId, DeckPermit, Error, MemoId, ProjectRequest, Qualification, SpanId, ViewId,
                ViewPhase,
                view::{EffectPosition, VIEW_PINS, VIEW_TURNS},
            },
            material::grip,
            pager::{RecoveryAttempt, RecoveryDecision, RecoveryInput},
            pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, Registration},
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::memory::mmu::treaty::Privilege,
};

/// A retry discovers the original request before touching a new receiver.
/// Only this module can assemble a new resolution. Mapping rechecks it
/// under the Turn that observes a live View or adopts the prepared access.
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

    pub(in crate::basis::mapping) fn span(&self) -> SpanId {
        self.span
    }

    pub(crate) fn existing(&self) -> Option<MemoId> {
        self.existing
    }

    pub(in crate::basis::mapping) fn permit(&self) -> HoldingAccess<DeckPermit> {
        self.permit
    }

    pub(in crate::basis::mapping) fn privilege(&self) -> Privilege {
        self.privilege
    }

    pub(crate) fn plan_grant(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.grant.plan_admission(plan).map_err(Error::Pend)
    }

    pub(in crate::basis::mapping) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan).map_err(Error::Flat)?;
        self.plan_grant(plan)?;
        self.permit.plan(plan).map_err(Error::Pend)
    }

    pub(in crate::basis::mapping) fn validate(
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

    /// Reuse a live View without adopting another access. Only an absent
    /// endpoint can fall through to Project. A refused observation leaves
    /// the attempt and the original preparation untouched.
    pub(crate) fn observe(
        &self,
        input: &grip::Hint,
        qualification: &'static Qualification,
        mode: TurnMode,
        installed: impl FnOnce() -> Result<(), Error>,
        active: impl FnOnce(EffectPosition, Privilege) -> Result<(), Error>,
    ) -> Result<Option<ViewId>, Error> {
        let memo = self.existing.ok_or(Error::Scope)?;
        let binding = self.binding.locator();
        let Some(id) = binding
            .state()
            .acquire(|state| state.at_endpoints(memo, self.binding))??
        else {
            return Ok(None);
        };
        let admission = binding.view_admission(id)?;
        let mut workspace = TurnWorkspace::<
            { 3 + VIEW_TURNS + RecoveryWindow::TURNS + 2 * HOLDING_TURNS + CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; VIEW_PINS + RecoveryWindow::PINS + 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        admission.plan(&mut plan)?;
        self.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            let state = held.access(binding.state()).expect("original Nest");
            let range = state.recovery_memo_target(memo, self.span, input.slice())?;
            let audience = state.source_audience(self.binding, qualification, input.audience)?;
            input.check_prepared(held, audience).map_err(Error::Cell)?;
            self.validate(held, range, input)?;
            installed()?;
            let revision =
                admission.with_refreshed_view(binding, held, qualification, |edit, _| {
                    let view = edit.view();
                    active(view.effect_position(id)?, self.privilege)?;
                    if view.phase() != ViewPhase::Active || !view.rights().covers(input.rights()) {
                        return Err(Error::Shut);
                    }
                    Ok(view.revision())
                })?;
            self.record(held, id, revision);
            Ok(Some(id))
        })?
    }

    pub(in crate::basis::mapping) fn record(
        &self,
        held: &mut TurnAccess<'_>,
        view: ViewId,
        revision: u64,
    ) {
        held.access(self.binding.state())
            .expect("original Nest")
            .publish_recovery_result(self.attempt, self.input, view, revision);
    }
}

impl super::super::State {
    /// Select the original window for a native projection. A User
    /// source requires its exact recovery attempt and receiving grant.
    pub(crate) fn project_source(
        &self,
        placement: Option<SpanId>,
        request: ProjectRequest,
        resolution: Option<&Resolution>,
    ) -> Result<(Option<RecoveryWindow>, Privilege), Error> {
        let source = self.projection_source(placement, request.deck())?;
        match (source, resolution) {
            (Some((window, privilege)), Some(work))
                if placement == Some(work.span)
                    && request.permit == work.permit
                    && privilege == work.privilege =>
            {
                Ok((Some(window), privilege))
            }
            (Some((window, Privilege::Kernel)), None) => Ok((Some(window), Privilege::Kernel)),
            (None, None) => Ok((None, Privilege::Kernel)),
            _ => Err(Error::Scope),
        }
    }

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
