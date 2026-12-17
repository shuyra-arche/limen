//! Observation rechecks the surviving native view. The incoming Cell
//! preparation stays with its original owner when no new view is installed.
use super::super::{Error, NestLocator, NestStorage, RecoveryAttempt, RecoveryDecision, ViewPhase};
use super::super::{MemoId, Placement};
use crate::basis::{
    nest::view::{VIEW_PINS, VIEW_TURNS},
    pend::{CHAIN_TURNS, HOLDING_PINS},
};
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};

impl NestStorage {
    pub(crate) fn plan_recovery_view(
        &self,
        id: super::super::ViewId,
        plan: &mut crate::utils::sync::treaty::TurnPlan<'_, '_>,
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
            .with_recovery_ready::<{ VIEW_TURNS + 1 + CHAIN_TURNS }, _>(
                attempt,
                mode,
                |_| (),
                |_| (),
            )?
            .is_some())
    }

    /// Commit a dependent admission while the exact view, source and
    /// request grants are still protected by their original owners.
    pub(crate) fn with_recovery_ready<'object, const N: usize, R>(
        &'static self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
        join: impl FnOnce(&mut crate::utils::sync::treaty::TurnPlan<'object, '_>),
        commit: impl FnOnce(&mut crate::utils::sync::treaty::TurnAccess<'_>) -> R,
    ) -> Result<Option<R>, Error> {
        let (terms, decision, grant) = self
            .state
            .acquire(|s| s.recovery.request_snapshot(attempt))??;
        let RecoveryDecision::Published {
            input,
            view: id,
            revision,
        } = decision
        else {
            return Ok(None);
        };
        let Some(grant) = grant else {
            return Ok(None);
        };
        let binding = NestLocator::new(self, terms.deck.nest());
        let memo = id.memo();
        let admission = match binding.view_admission(id) {
            Ok(a) => a,
            Err(Error::Gone) => return Ok(None),
            Err(e) => return Err(e),
        };
        let qualification = admission.qualification();
        let mut space = TurnWorkspace::<N>::new();
        let mut pins = [const { None }; VIEW_PINS + HOLDING_PINS];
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
            let current = state.recovery.request(attempt)?;
            if current.decision != decision || current.grant_locator() != Some(grant) {
                return Ok(None);
            }
            let (source, extent) = state.checked_recovery_extent(terms)?;
            let m = state.address.memos.original(memo)?;
            if !m.admits_project()
                || m.placement != Placement::Reserved(terms.span)
                || m.range != extent.range
            {
                return Ok(None);
            }
            let target = m.target(&state.view_index);
            let window = source.source;
            window
                .check_resident(held, extent.offset, target, input.held, input.publication)
                .map_err(Error::Flat)?;
            binding.require_deck(held, id.deck())?;
            let ready =
                admission.with_refreshed_view(binding, held, qualification, |edit, _| {
                    Ok(edit.view().revision() == revision
                        && edit.view().phase() == ViewPhase::Active
                        && edit.view().rights().covers(terms.access))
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
    /// recovery result against its still-live view.
    pub(crate) fn recovery_memo_target(
        &self,
        memo: MemoId,
        span: super::super::SpanId,
        target: crate::basis::cell::Slice,
    ) -> Result<
        (
            limen_treaty::model::NestRange,
            limen_treaty::model::NestRange,
        ),
        Error,
    > {
        let original = self.address.memos.original(memo)?;
        if !original.admits_project()
            || original.placement != Placement::Reserved(span)
            || original.target(&self.view_index) != target
        {
            return Err(Error::Conflict);
        }
        let range = original.range;
        self.address.allows_new_effect(range)?;
        let interval = self.address.spans.observe(span)?.range;
        Ok((range, interval))
    }

    fn view_source(
        &mut self,
        id: super::super::ViewId,
    ) -> Result<crate::basis::flat::RecoveryWindow, Error> {
        let placement = self.original_view(id)?.placement;
        Ok(self
            .placement_source(placement)?
            .ok_or(Error::State)?
            .source)
    }
}
impl NestLocator<'static> {
    pub(crate) fn check_recovery_view(
        self,
        id: super::super::ViewId,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    ) -> Result<bool, Error> {
        held.access(self.state())
            .expect("original Nest")
            .original_view(id)?;
        Ok(self.recovery_ceiling(id.memo(), held)?.is_some())
    }

    pub(crate) fn recovery_ceiling(
        self,
        id: MemoId,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    ) -> Result<Option<crate::basis::cell::Rights>, Error> {
        let state = held.access(self.state()).expect("original Nest");
        let map = state.address.memos.original(id)?;
        let Placement::Reserved(span) = map.placement else {
            return Err(Error::State);
        };
        let bond = state.recovery_for(span)?;
        let (source, ceiling) = (bond.source, bond.ceiling);
        let (range, target) = (map.range, map.target(&state.view_index));
        let interval = state.address.spans.observe(span)?.range;
        use crate::basis::{flat, pend};
        let extent = source
            .coordinates()
            .locate(interval, range.start())
            .ok_or(Error::Scope)?;
        if range != extent.range {
            return Ok(None);
        }
        match source
            .validate(held)
            .and_then(|()| source.check_bound(held, self.slot, span))
            .and_then(|()| source.observe_resident(held, extent.offset, target))
        {
            Ok(()) => Ok(Some(ceiling)),
            Err(
                flat::Error::Scope
                | flat::Error::Gone
                | flat::Error::Shut
                | flat::Error::Pend(pend::Error::Revoked | pend::Error::Exhausted),
            ) => Ok(None),
            Err(e) => Err(Error::Flat(e)),
        }
    }
}

impl super::super::State {
    pub(crate) fn check_fault_position(
        &self,
        terms: super::super::RecoveryAddress,
        range: limen_treaty::model::NestRange,
    ) -> Result<(), Error> {
        self.address.allows_new_effect(range)?;
        if let Some((id, memo)) = self.address.memos.at(terms.address) {
            if memo.placement != super::super::Placement::Reserved(terms.span)
                || memo.range != range
                || !memo.admits_project()
                || self.at_endpoints(id, terms.deck)?.is_some()
            {
                return Err(Error::Shut);
            }
        }
        Ok(())
    }
}
