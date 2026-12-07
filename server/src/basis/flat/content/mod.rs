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
        cell::{AccessId, MaintenanceId},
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

pub type ContentVersion = NonZeroU64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentDecisionId(Key<FlatId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentPublication {
    pub decision: ContentDecisionId,
    pub version: ContentVersion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentDisposition {
    Candidate,
    Resident(ContentPublication),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentBoundary {
    pub held: HeldAt,
    pub maintenance: MaintenanceId,
    pub after: Option<AccessId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentAction {
    Preserve(ContentVersion),
    Restore(ContentVersion),
    Resume(ContentVersion),
    Discard,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentSpec {
    pub boundary: ContentBoundary,
    pub action: ContentAction,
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
    spec: ContentSpec,
    role: ContentEvidenceRole,
}

impl ContentEvidencePermit {
    pub(super) fn terms(spec: ContentSpec) -> (FlatId, [Self; 1]) {
        let role = match spec.action {
            ContentAction::Preserve(_) => ContentEvidenceRole::Saved,
            ContentAction::Restore(_) | ContentAction::Resume(_) => ContentEvidenceRole::Accepted,
            ContentAction::Discard => ContentEvidenceRole::Discarded,
        };
        (spec.boundary.held.flat, [Self { spec, role }])
    }

    pub fn spec(self) -> ContentSpec {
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
pub type ContentEvidence = consent::Holding<FlatId, ContentEvidencePermit>;

/// The original decision and its actual independently received evidence.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct ContentEvidenceBinding {
    id: ContentDecisionId,
    spec: ContentSpec,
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
        evidence: &ContentEvidence,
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
pub enum ContentState {
    Prepared,
    Cancelled,
    Preserved(ContentVersion),
    Restored(ContentPublication),
    Resumed(ContentPublication),
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentDecision {
    pub id: ContentDecisionId,
    pub spec: ContentSpec,
    pub state: ContentState,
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
pub(super) struct ContentHolding {
    disposition: ContentDisposition,
    prepared: Option<ContentDecisionId>,
}

impl ContentHolding {
    pub(super) fn candidate() -> Self {
        Self {
            disposition: ContentDisposition::Candidate,
            prepared: None,
        }
    }

    pub(super) fn disposition(&self) -> ContentDisposition {
        self.disposition
    }

    pub(super) fn resident(publication: ContentPublication) -> Self {
        Self {
            disposition: ContentDisposition::Resident(publication),
            prepared: None,
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.prepared.is_some()
    }

    pub(super) fn settled_publication(&self) -> Option<ContentPublication> {
        match self.disposition {
            ContentDisposition::Resident(publication) if !self.has_pending() => Some(publication),
            _ => None,
        }
    }

    fn forget(&mut self, decision: ContentDecisionId) {
        if self.prepared == Some(decision) {
            self.prepared = None;
        }
    }
}

fn admit_action(
    phase: Phase,
    disposition: ContentDisposition,
    action: ContentAction,
) -> Result<ContentExit, ContentError> {
    match (phase, disposition, action) {
        (Phase::Open, ContentDisposition::Candidate, ContentAction::Restore(_)) => {
            Ok(ContentExit::Open)
        }
        (
            Phase::Open,
            ContentDisposition::Resident(publication),
            ContentAction::Resume(version),
        ) if publication.version == version => Ok(ContentExit::Open),
        (
            Phase::Open | Phase::Shutting,
            ContentDisposition::Resident(publication),
            ContentAction::Preserve(version),
        ) if publication.version == version => Ok(ContentExit::Release),
        (Phase::Shutting, ContentDisposition::Resident(_), ContentAction::Discard) => {
            Ok(ContentExit::Release)
        }
        _ => Err(ContentError::Action),
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/flat/content.rs"]
mod tests;
