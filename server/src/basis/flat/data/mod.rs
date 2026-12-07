//! Content vocabulary and evidence for Recoverable Flat decisions.
//!
//! Only the Flat transaction uses this index, under the original Flat Turn.
//! The transaction must resolve the actual source authority, role and request,
//! prepare any evidence delivery, and validate the original Cell/Holding and
//! current control before committing a plan. An identity, snapshot or plan
//! returned here confers no authority on its own.

use core::{marker::PhantomData, num::NonZeroU64};

use crate::{
    basis::{
        cage::consent::{self, IssueId},
        cell::{CareId, UseId},
        pend,
    },
    metal::{identity::treaty::Key, sync::treaty::TurnAccess},
};

use super::{FlatId, HeldAt, Phase};

mod confirmation;
mod disposition;
mod index;
mod recoverable;
mod source;

pub(crate) use source::BoundSource;
pub use source::{RecoveryWindow, ResidentPage};

pub(in crate::basis) use confirmation::IssueSeal as EvidenceIssueSeal;
pub use confirmation::{ContentConfirmation, ContentConfirmationReceipt};
pub use index::{ContentHistoryCursor, ContentHistoryDiscovery, ContentStorage};
pub(in crate::basis) use recoverable::FoundingSeal;
pub(super) use recoverable::{DELETE_POSITION, RecoveryContract};
pub use recoverable::{
    RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoverableObject, RecoveryConsent,
    RecoveryHolding, RecoveryIssue, RecoveryIssuer, RecoveryOffer, RecoveryPermit,
    RecoveryReceiver, RecoveryReference, RecoveryRole,
};

pub type Version = NonZeroU64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecisionId(Key<FlatId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Publication {
    pub decision: DecisionId,
    pub version: Version,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Residence {
    Candidate,
    Resident(Publication),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Boundary {
    pub held: HeldAt,
    pub maintenance: CareId,
    pub after: Option<UseId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Preserve(Version),
    Restore(Version),
    Resume(Version),
    Discard,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spec {
    pub boundary: Boundary,
    pub action: Action,
}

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
    role: ContentEvidenceRole,
}

impl ContentEvidencePermit {
    pub(super) fn terms(spec: Spec) -> (FlatId, [Self; 1]) {
        let role = match spec.action {
            Action::Preserve(_) => ContentEvidenceRole::Saved,
            Action::Restore(_) | Action::Resume(_) => ContentEvidenceRole::Accepted,
            Action::Discard => ContentEvidenceRole::Discarded,
        };
        (spec.boundary.held.flat, [Self { spec, role }])
    }

    pub fn spec(self) -> Spec {
        self.spec
    }

    pub fn role(self) -> ContentEvidenceRole {
        self.role
    }
}

pub type ContentEvidenceIssue = consent::OfferSlot<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceIssuer = consent::Issuer<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceOffer = consent::Offer<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceReceiver = consent::ConsentSlot<FlatId, ContentEvidencePermit>;
pub type ContentEvidenceConsent = consent::Consent<FlatId, ContentEvidencePermit>;
pub type Evidence = consent::Holding<FlatId, ContentEvidencePermit>;

/// The original decision and its actual independently received evidence.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct ContentEvidenceBinding {
    id: DecisionId,
    spec: Spec,
    issue: IssueId,
}

pub(super) struct ResolvedContentEvidence<'held> {
    original: ContentEvidenceBinding,
    turn: PhantomData<&'held mut &'held ()>,
}

impl ContentEvidenceBinding {
    pub(super) fn resolve<'held>(
        self,
        held: &mut TurnAccess<'held>,
        evidence: &Evidence,
    ) -> Result<ResolvedContentEvidence<'held>, ContentError> {
        let (flat, [expected]) = ContentEvidencePermit::terms(self.spec);
        let permit = evidence
            .resolve(held, self.issue, flat)
            .map_err(ContentError::Pend)?;
        if permit != expected {
            return Err(ContentError::Scope);
        }
        Ok(ResolvedContentEvidence {
            original: self,
            turn: PhantomData,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionState {
    Prepared,
    Cancelled,
    Preserved(Version),
    Restored(Publication),
    Resumed(Publication),
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decision {
    pub id: DecisionId,
    pub spec: Spec,
    pub state: DecisionState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ContentExit {
    Open,
    Release,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentError {
    Scope,
    Busy,
    Gone,
    Capacity,
    Exhausted,
    Action,
    Pend(pend::Error),
}

/// Companion state of one exact Recoverable Holding. There is at most one
/// prepared decision per Holding, while terminal decisions are independent.
pub(super) struct Data {
    disposition: Residence,
    prepared: Option<DecisionId>,
}

impl Data {
    pub(super) fn candidate() -> Self {
        Self {
            disposition: Residence::Candidate,
            prepared: None,
        }
    }

    pub(super) fn disposition(&self) -> Residence {
        self.disposition
    }

    pub(super) fn resident(publication: Publication) -> Self {
        Self {
            disposition: Residence::Resident(publication),
            prepared: None,
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.prepared.is_some()
    }

    pub(super) fn settled_publication(&self) -> Option<Publication> {
        match self.disposition {
            Residence::Resident(publication) if !self.has_pending() => Some(publication),
            _ => None,
        }
    }

    fn forget(&mut self, decision: DecisionId) {
        if self.prepared == Some(decision) {
            self.prepared = None;
        }
    }
}

fn admit_action(
    phase: Phase,
    disposition: Residence,
    action: Action,
) -> Result<ContentExit, ContentError> {
    match (phase, disposition, action) {
        (Phase::Living, Residence::Candidate, Action::Restore(_)) => Ok(ContentExit::Open),
        (Phase::Living, Residence::Resident(publication), Action::Resume(version))
            if publication.version == version =>
        {
            Ok(ContentExit::Open)
        }
        (
            Phase::Living | Phase::Retiring,
            Residence::Resident(publication),
            Action::Preserve(version),
        ) if publication.version == version => Ok(ContentExit::Release),
        (Phase::Retiring, Residence::Resident(_), Action::Discard) => Ok(ContentExit::Release),
        _ => Err(ContentError::Action),
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/flat/content.rs"]
mod tests;
