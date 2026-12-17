//! Evidence terms and exact observation under the joint original Turn.
use super::{Action, ContentError, DecisionId, FlatId, Spec};
use crate::{
    basis::{
        cage::consent::{self, IssueId},
        flat::TurnScope,
    },
    utils::sync::treaty::TurnAccess,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentEvidenceRole {
    Saved,
    Accepted,
    Discarded,
}

/// The source's fixed evidence role. A term may be observed before the
/// authorized Flat jointly binds an actual issue to a decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentEvidencePermit {
    spec: Spec,
}

impl ContentEvidencePermit {
    pub(super) fn terms(spec: Spec) -> (FlatId, [Self; 1]) {
        (spec.boundary.held.flat(), [Self { spec }])
    }

    pub fn spec(self) -> Spec {
        self.spec
    }

    pub fn role(self) -> ContentEvidenceRole {
        match self.spec.action {
            Action::Preserve(_) => ContentEvidenceRole::Saved,
            Action::Restore(_) | Action::Resume(_) => ContentEvidenceRole::Accepted,
            Action::Discard => ContentEvidenceRole::Discarded,
        }
    }
}

pub type ContentEvidenceIssue = consent::Group<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceIssuer = consent::Issuer<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceOffer = consent::Offer<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceReceiver = consent::Target<FlatId, ContentEvidencePermit>;
pub type ContentEvidenceConsent = consent::Consent<FlatId, ContentEvidencePermit>;
pub type Evidence = consent::Receiver<FlatId, ContentEvidencePermit, consent::Handle>;

/// The original decision and its actual independently received evidence.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct ContentEvidenceBinding {
    pub(super) id: DecisionId,
    pub(super) terms: super::decision::Terms,
    pub(super) issue: IssueId,
}

pub(super) struct ResolvedContentEvidence<'held> {
    pub(super) original: ContentEvidenceBinding,
    _turn: TurnScope<'held>,
}

impl ContentEvidenceBinding {
    pub(super) fn spec(self) -> Spec {
        self.terms.spec(self.id.0.scope())
    }

    pub(super) fn resolve<'held>(
        self,
        held: &mut TurnAccess<'held>,
        evidence: &Evidence,
    ) -> Result<ResolvedContentEvidence<'held>, ContentError> {
        let (flat, [expected]) = ContentEvidencePermit::terms(self.spec());
        let permit = evidence
            .resolve(held, self.issue, flat)
            .map_err(ContentError::Pend)?;
        if permit != expected {
            return Err(ContentError::Scope);
        }
        Ok(ResolvedContentEvidence {
            original: self,
            _turn: TurnScope::new(held),
        })
    }
}
