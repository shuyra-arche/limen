//! Residence and pending decision of each Recoverable Slot.
//!
//! Only the Flat transaction changes this state, under the original Flat Turn.
//! The transaction must resolve the actual source authority, role and request,
//! prepare any evidence delivery, and validate the original Cell/Slot and
//! current control before committing a plan. An identity, snapshot or plan
//! returned here confers no authority on its own.

use crate::{basis::pend, utils::identity::treaty::Key};

use super::{FlatId, HeldAt, Phase};

mod confirmation;
mod construction;
mod contract;
mod decision;
mod disposition;
pub(super) use disposition::SettledContent;
mod evidence;
mod index;
mod source;

pub use source::{RecoveryWindow, ResidentPage};

pub(in crate::basis) use confirmation::IssueSeal as EvidenceIssueSeal;
pub use confirmation::{ContentConfirmation, ContentConfirmationReceipt};
pub(in crate::basis) use construction::FoundingSeal;
pub use construction::{RecoverableConstruction, RecoverableObject};
pub(super) use contract::{DELETE_POSITION, Source};
pub use contract::{
    RECOVERY_ROLE_COUNT, RecoveryConsent, RecoveryHolding, RecoveryIssue, RecoveryIssuer,
    RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryReference, RecoveryRole,
};
pub use index::{ContentHistoryCursor, ContentHistoryDiscovery, ContentStorage};

pub use decision::{Action, Boundary, Decision, DecisionId, DecisionState, Spec, Version};
use evidence::{ContentEvidenceBinding, ResolvedContentEvidence};
pub use evidence::{
    ContentEvidenceConsent, ContentEvidenceIssue, ContentEvidenceIssuer, ContentEvidenceOffer,
    ContentEvidencePermit, ContentEvidenceReceiver, ContentEvidenceRole, Evidence,
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Publication {
    pub decision: DecisionId,
    pub version: Version,
}

// A live Slot and every record in the content directory are scoped
// by their original Flat. The decision key survives acknowledgments,
// so an equal version on a reused position cannot substitute for it.
pub(super) type LocalPublication = (Key<()>, Version);

impl Publication {
    fn local(self, flat: FlatId) -> LocalPublication {
        assert_eq!(self.decision.0.scope(), flat);
        (self.decision.0.local(), self.version)
    }

    pub(super) fn at(flat: FlatId, (decision, version): LocalPublication) -> Self {
        Self {
            decision: DecisionId(decision.in_scope(flat)),
            version,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Residence {
    Candidate,
    Resident(Publication),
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

/// Companion state of one exact Recoverable Slot. There is at most one
/// prepared decision per Slot, while terminal decisions are independent.
pub(super) struct Data {
    publication: Option<LocalPublication>,
    prepared: Option<Key<()>>,
}

impl Data {
    pub(super) fn candidate() -> Self {
        Self {
            publication: None,
            prepared: None,
        }
    }

    pub(super) fn disposition(&self, flat: FlatId) -> Residence {
        match self.publication {
            Some(original) => Residence::Resident(Publication::at(flat, original)),
            None => Residence::Candidate,
        }
    }

    pub(super) fn resident(publication: LocalPublication) -> Self {
        Self {
            publication: Some(publication),
            prepared: None,
        }
    }

    fn pending(&self, flat: FlatId) -> Option<DecisionId> {
        self.prepared.map(|key| DecisionId(key.in_scope(flat)))
    }

    pub(super) fn has_pending(&self) -> bool {
        self.prepared.is_some()
    }

    pub(super) fn settled_publication(&self) -> Option<LocalPublication> {
        self.publication.filter(|_| !self.has_pending())
    }

    fn forget(&mut self, flat: FlatId, decision: DecisionId) {
        if self.pending(flat) == Some(decision) {
            self.prepared = None;
        }
    }
}

impl Action {
    /// Retirement closes only actions that would reopen the Cell.
    fn exit(self) -> ContentExit {
        match self {
            Action::Restore(_) | Action::Resume(_) => ContentExit::Open,
            Action::Preserve(_) | Action::Discard => ContentExit::Release,
        }
    }
}

impl Residence {
    fn admit(self, phase: Phase, action: Action) -> Result<ContentExit, ContentError> {
        let exit = action.exit();
        match phase {
            Phase::Living if action != Action::Discard => {}
            Phase::Retiring if exit == ContentExit::Release => {}
            _ => return Err(ContentError::Action),
        }
        match (self, action) {
            (Residence::Candidate, Action::Restore(_))
            | (Residence::Resident(_), Action::Discard) => Ok(exit),
            (
                Residence::Resident(publication),
                Action::Resume(version) | Action::Preserve(version),
            ) if publication.version == version => Ok(exit),
            _ => Err(ContentError::Action),
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/flat/content.rs"]
mod tests;
