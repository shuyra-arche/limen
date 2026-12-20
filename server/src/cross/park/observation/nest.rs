//! View accessibility and the terminal decision of an exact recovery attempt.

use crate::{
    basis::{
        mapping::{self, DeckId, ViewId, view::ViewAdmission},
        pager::{RecoveryAttempt, RecoveryDecision},
        pend,
        sign::WaitOutcome,
    },
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

use super::Error;

/// The original revision or attempt is sufficient for discovery. Neither
/// provides the Deck INSPECT grant checked when the wait is admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NestCondition {
    /// The named revision is synchronized and its gates are still open.
    Accessible(ViewId, u64),
    /// The named attempt has reached a terminal decision.
    Recovery(RecoveryAttempt),
}

impl NestCondition {
    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Accessible(view, _) => plan.insert(view.deck().state()).expect("original Nest"),
            Self::Recovery(attempt) => attempt.plan_observation(plan),
        }
    }

    pub(super) fn deck(&self, held: &mut TurnAccess<'_>) -> Result<DeckId, Error> {
        match self {
            Self::Accessible(view, _) => Ok(view.deck()),
            Self::Recovery(attempt) => attempt
                .observe(held)
                .map(|(deck, _)| deck)
                .map_err(nest_error),
        }
    }

    pub(super) fn probe(
        &self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<Option<ViewAdmission>, Error> {
        let Self::Accessible(view, _) = self else {
            return Ok(None);
        };
        let binding = view.deck().locator();
        match binding.view_admission(*view).and_then(|admission| {
            admission.plan(plan)?;
            Ok(admission)
        }) {
            Ok(admission) => Ok(Some(admission)),
            Err(mapping::Error::Gone) => Ok(None),
            Err(mapping::Error::Pend(pend::Error::Receiver)) => Err(Error::Busy),
            Err(error) => Err(nest_error(error)),
        }
    }

    pub(super) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ViewAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        let ready = match self {
            Self::Accessible(view, revision) => {
                let admission = probe.ok_or(Error::Gone)?;
                let binding = view.deck().locator();
                match admission.accessible(binding, held, *revision) {
                    Err(mapping::Error::Shut) => return Ok(Some(WaitOutcome::SourceShut)),
                    result => result.map_err(nest_error)?,
                }
            }
            Self::Recovery(attempt) => {
                let (_, decision) = attempt.observe(held).map_err(nest_error)?;
                decision != RecoveryDecision::Waiting
            }
        };
        Ok(ready.then_some(WaitOutcome::Event))
    }

    /// Interpret disappearance or a transient native gate after acceptance.
    /// Admission itself still rejects a stale or busy source.
    pub(super) fn poll(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ViewAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        match self.condition(held, probe) {
            Err(Error::Gone) => Ok(Some(WaitOutcome::SourceShut)),
            Err(Error::Busy) => Ok(None),
            outcome => outcome,
        }
    }

    pub(super) fn retain(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if let Self::Recovery(attempt) = self {
            attempt.retain_observation(held).map_err(nest_error)?;
        }
        Ok(())
    }

    pub(super) fn release(&self, held: &mut TurnAccess<'_>) {
        if let Self::Recovery(attempt) = self {
            attempt.release_observation(held);
        }
    }
}

fn nest_error(error: mapping::Error) -> Error {
    match error {
        mapping::Error::Acquire(error) => error.into(),
        mapping::Error::Gone => Error::Gone,
        mapping::Error::Busy => Error::Busy,
        mapping::Error::Capacity => Error::Capacity,
        other => other.into(),
    }
}
