//! Evidence terms and exact observation under the joint original Turn.
use super::{Action, ContentError, DecisionId, FlatId, Spec};
use crate::{
    basis::cage::consent::{self, IssueId},
    utils::sync::treaty::TurnAccess,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentEvidenceRole {
    Saved,
    Accepted,
    Discarded,
}

impl Spec {
    /// A role is only a projection. Consent and resolution compare the
    /// complete declaration, including its exact boundary and action.
    pub fn evidence_role(self) -> ContentEvidenceRole {
        match self.action {
            Action::Preserve(_) => ContentEvidenceRole::Saved,
            Action::Restore(_) | Action::Resume(_) => ContentEvidenceRole::Accepted,
            Action::Discard => ContentEvidenceRole::Discarded,
        }
    }
}

pub type ContentEvidenceIssue = consent::Group<FlatId, Spec, 1>;
pub type ContentEvidenceIssuer = consent::Issuer<FlatId, Spec, 1>;
pub type ContentEvidenceOffer = consent::Offer<FlatId, Spec, 1>;
pub type ContentEvidenceReceiver = consent::Target<FlatId, Spec>;
pub type ContentEvidenceConsent = consent::Consent<FlatId, Spec>;
pub type Evidence = consent::Receiver<FlatId, Spec, consent::Handle>;

/// The original decision and its actual independently received evidence.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ContentEvidenceBinding {
    pub(super) id: DecisionId,
    pub(super) terms: super::decision::Terms,
    pub(super) issue: IssueId,
}

impl ContentEvidenceBinding {
    pub(super) fn spec(self) -> Spec {
        self.terms.spec(self.id.key().scope())
    }

    pub(super) fn check_evidence(
        self,
        held: &mut TurnAccess<'_>,
        evidence: &Evidence,
    ) -> Result<(), ContentError> {
        let expected = self.spec();
        let permit = evidence
            .resolve(held, self.issue, expected.boundary.held.flat())
            .map_err(ContentError::Pend)?;
        if permit != expected {
            return Err(ContentError::Scope);
        }
        Ok(())
    }
}
