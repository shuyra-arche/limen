//! Residence and pending decision of each Recoverable Slot.
//!
//! Only the Flat transaction changes this state, under the original Flat Turn.
//! The transaction must resolve the actual source authority, role and request,
//! prepare any evidence delivery, and validate the original Cell/Slot and
//! current control before committing a plan. An identity, snapshot or plan
//! returned here confers no authority on its own.

use crate::{
    basis::{
        cage::consent::IssueId,
        care::{CareId, CarePhase},
        material::grip,
        pend,
    },
    utils::identity::treaty::Key,
};
use core::num::NonZeroU64;
use index::ContentIndex;
use limen_treaty::model::PageOffset;

use super::{CareResult, FlatId, HeldAt, Phase, TurnAccess, TurnScope, identity::Id};

mod confirmation;
mod construction;
mod contract;
mod disposition;
pub(super) use disposition::SettledContent;
mod index;
mod source;

pub use source::{RecoveryWindow, ResidentPage};

pub(in crate::basis) use confirmation::IssueSeal as EvidenceIssueSeal;
pub(in crate::basis) use construction::FoundingSeal;
pub use construction::{RecoverableConstruction, RecoverableObject};
pub(super) use contract::{DELETE_POSITION, Source};
pub use contract::{
    RECOVERY_ROLE_COUNT, RecoveryConsent, RecoveryHolding, RecoveryIssue, RecoveryIssuer,
    RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryReference, RecoveryRole,
};
pub use index::{ContentHistoryCursor, ContentHistoryDiscovery, ContentStorage};

pub use confirmation::{
    ContentConfirmation, ContentConfirmationReceipt, ContentEvidenceConsent, ContentEvidenceIssue,
    ContentEvidenceIssuer, ContentEvidenceOffer, ContentEvidenceReceiver, ContentEvidenceRole,
    Evidence,
};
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Publication {
    pub decision: DecisionId,
    pub version: Version,
}

// A live Slot, the content directory and a retained recovery result
// each name their original Flat. The decision key survives acknowledgments,
// so an equal version on a reused position cannot substitute for it.
pub(in crate::basis) type LocalPublication = (Id<Key<()>>, Version);

impl Publication {
    pub(in crate::basis) fn local(self, flat: FlatId) -> LocalPublication {
        assert_eq!(self.decision.key().scope(), flat);
        (self.decision.local(), self.version)
    }

    pub(in crate::basis) fn at(flat: FlatId, (decision, version): LocalPublication) -> Self {
        Self {
            decision: decision.in_scope(flat),
            version,
        }
    }
}

pub type Version = NonZeroU64;

/// An issued position in the original Flat's content history.
pub type DecisionId = Id<Key<FlatId>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Boundary {
    pub held: HeldAt,
    pub maintenance: CareId,
    pub after: Option<grip::Id>,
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

impl Action {
    fn authority(self) -> RecoveryRole {
        RecoveryRole::ContentAuthority {
            discard: self == Self::Discard,
        }
    }

    fn exit(self) -> CareResult {
        match self {
            Self::Restore(_) | Self::Resume(_) => CareResult::Opened,
            Self::Preserve(_) | Self::Discard => CareResult::Released,
        }
    }

    /// A Candidate has no publication. A Resident is bound to the
    /// version of its current publication until this decision commits.
    fn admit(
        self,
        phase: Phase,
        publication: Option<LocalPublication>,
    ) -> Result<CareResult, ContentError> {
        use Phase::{Living, Retiring};
        match (self, phase, publication) {
            (Self::Restore(_), Living, None) => {}
            (Self::Resume(v), Living, Some((_, original)))
            | (Self::Preserve(v), Living | Retiring, Some((_, original)))
                if v == original => {}
            (Self::Discard, Retiring, Some(_)) => {}
            _ => return Err(ContentError::Action),
        }
        Ok(self.exit())
    }

    // Both publication and later replay use this original decision key.
    fn committed(self, decision: DecisionId) -> DecisionState {
        match self {
            Self::Restore(version) => DecisionState::Restored(Publication { decision, version }),
            Self::Resume(version) => DecisionState::Resumed(Publication { decision, version }),
            Self::Preserve(version) => DecisionState::Preserved(version),
            Self::Discard => DecisionState::Discarded,
        }
    }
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

// Both independent histories know their original Flat. The maintenance
// round identifies the Cell. Neither history may consult a reused Slot,
// Cell, issuer or receiver when reconstructing the request.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Terms {
    slot: (PageOffset, Key<()>),
    maintenance: CareId,
    after: Option<Key<()>>,
    action: Action,
}

impl Terms {
    fn checked(spec: Spec) -> Result<Self, ContentError> {
        let Boundary {
            held,
            maintenance,
            after,
        } = spec.boundary;
        let after = after
            .map(|access| maintenance.position(access).ok_or(ContentError::Scope))
            .transpose()?;
        Ok(Self {
            slot: held.local(),
            maintenance,
            after,
            action: spec.action,
        })
    }

    fn spec(self, flat: FlatId) -> Spec {
        Spec {
            boundary: Boundary {
                held: HeldAt::at(flat, self.slot),
                maintenance: self.maintenance,
                after: self.after.map(|key| self.maintenance.access(key)),
            },
            action: self.action,
        }
    }
}

/// The original declaration and its exact delivery issue. Only the live
/// receiver with that issue can supply proof for a commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ContentEvidenceBinding {
    id: DecisionId,
    terms: Terms,
    issue: IssueId,
}

impl ContentEvidenceBinding {
    fn spec(self) -> Spec {
        self.terms.spec(self.id.key().scope())
    }

    /// Resolve the actual receiver before looking up the Slot again. Only
    /// the check of that same binding can authorize a commit in this Turn.
    fn resolve<'turn>(
        self,
        held: &mut TurnAccess<'turn>,
        proof: &Evidence,
        boundary: Boundary,
        stable: CarePhase,
    ) -> Result<
        impl FnOnce(&ContentIndex, &Data, Phase, CareResult) -> Admission<'turn> + use<'turn>,
        ContentError,
    > {
        let expected = self.spec();
        let permit = proof
            .resolve(held, self.issue, expected.boundary.held.flat())
            .map_err(ContentError::Pend)?;
        if permit != expected {
            return Err(ContentError::Scope);
        }
        let turn = TurnScope::new(held);
        Ok(move |index: &ContentIndex, data: &Data, phase, exit| {
            // The decision key supplies the original Flat. Checking the
            // pending record also compares the complete scoped boundary.
            let record = index.original(self.id)?;
            let expected = record.pending(self.id, boundary, data.publication)?;
            if data.pending(index.scope()) != Some(self.id) || self != expected {
                return Err(ContentError::Scope);
            }
            Data::check_stable(expected.spec(), stable)?;
            let admitted = expected.terms.action.admit(phase, data.publication)?;
            if admitted != exit {
                return Err(ContentError::Action);
            }
            Ok(Settlement {
                id: self.id,
                exit: admitted,
                _turn: turn,
            })
        })
    }
}

/// Companion state of one exact Recoverable Slot. There is at most one
/// prepared decision per Slot, while terminal decisions are independent.
pub(super) struct Data {
    publication: Option<LocalPublication>,
    prepared: Option<Id<Key<()>>>,
}

impl Data {
    pub(super) fn empty() -> Self {
        Self {
            publication: None,
            prepared: None,
        }
    }

    pub(super) fn publication(&self, flat: FlatId) -> Option<Publication> {
        self.publication
            .map(|original| Publication::at(flat, original))
    }

    fn pending(&self, flat: FlatId) -> Option<DecisionId> {
        self.prepared.map(|key| key.in_scope(flat))
    }

    pub(super) fn has_pending(&self) -> bool {
        self.prepared.is_some()
    }

    fn forget(&mut self, flat: FlatId, decision: DecisionId) {
        if self.pending(flat) == Some(decision) {
            self.prepared = None;
        }
    }
}

/// The plan must be consumed under the same protection as its checks.
struct ContentPreparation<'held> {
    _turn: TurnScope<'held>,
    terms: Terms,
    original: Option<LocalPublication>,
    previous: Option<DecisionId>,
}

/// The original decision keeps its immutable terms through this Turn.
/// Cancellation conveys no permission to publish a content result.
pub(in crate::basis) struct Settlement<'turn, Exit> {
    id: DecisionId,
    exit: Exit,
    _turn: TurnScope<'turn>,
}

type ContentCommit<'turn> = Settlement<'turn, CareResult>;
pub(in crate::basis) type ContentCancellation<'turn> = Settlement<'turn, ()>;

type Admission<'turn> = Result<ContentCommit<'turn>, ContentError>;

impl ContentCommit<'_> {
    fn result(&self) -> CareResult {
        self.exit
    }
}

impl Data {
    fn check_stable(spec: Spec, phase: CarePhase) -> Result<(), ContentError> {
        if phase
            != (CarePhase::Quiescent {
                after: spec.boundary.after,
            })
        {
            return Err(ContentError::Scope);
        }
        Ok(())
    }

    /// The actual Cell phase must have been read for the supplied exact
    /// maintenance identity under the same joint protection.
    fn plan_prepare<'turn>(
        &self,
        index: &ContentIndex,
        turn: TurnScope<'turn>,
        held: HeldAt,
        phase: Phase,
        stable: CarePhase,
        spec: Spec,
    ) -> Result<ContentPreparation<'turn>, ContentError> {
        index.check_boundary(held, spec.boundary)?;
        Self::check_stable(spec, stable)?;
        let terms = Terms::checked(spec)?;
        spec.action.admit(phase, self.publication)?;
        let original = self.publication;
        let previous = self.pending(index.scope());
        if let Some(id) = previous {
            let record = index.original(id)?;
            record.pending(id, spec.boundary, original)?;
            if record.live_issue(phase).is_some() {
                return Err(ContentError::Busy);
            }
            // Replacement will settle the exact cancelled opening. Capacity
            // failure must leave its Slot link and history untouched.
        }
        index.check_capacity()?;
        Ok(ContentPreparation {
            _turn: turn,
            terms,
            original,
            previous,
        })
    }

    /// Publish with the original trusted source's result and evidence role.
    /// All other involved owners must already have preflighted their writes.
    fn publish_prepared<'turn>(
        &mut self,
        index: &mut ContentIndex,
        _turn: TurnScope<'turn>,
        held: HeldAt,
        plan: ContentPreparation<'turn>,
        issue: IssueId,
    ) -> ContentEvidenceBinding {
        let terms = plan.terms;
        let boundary = terms.spec(index.scope()).boundary;
        assert_eq!(held, boundary.held);
        assert_eq!(self.publication, plan.original);
        assert_eq!(self.pending(index.scope()), plan.previous);
        if let Some(cancel) = plan.previous {
            self.settle(index, cancel, boundary, None);
        }
        let binding = index.publish_decision(terms, plan.original, issue);
        self.prepared = Some(binding.id.local());
        binding
    }

    /// Commit together with the Cell gate, Slot disposition or removal,
    /// return position where applicable, and the original request result.
    fn publish_commit<'turn>(
        &mut self,
        index: &mut ContentIndex,
        _turn: TurnScope<'turn>,
        boundary: Boundary,
        plan: ContentCommit<'turn>,
    ) {
        self.settle(index, plan.id, boundary, Some(plan.exit));
    }

    /// A new exception, withdrawal or end of the old round invalidates an
    /// exact prepared decision in the same transaction as the Cell change.
    pub(super) fn plan_cancel<'turn>(
        &self,
        index: &ContentIndex,
        turn: TurnScope<'turn>,
        held: HeldAt,
        boundary: Boundary,
    ) -> Result<Option<ContentCancellation<'turn>>, ContentError> {
        index.check_boundary(held, boundary)?;
        let Some(id) = self.pending(index.scope()) else {
            return Ok(None);
        };
        index
            .original(id)?
            .pending(id, boundary, self.publication)?;
        Ok(Some(Settlement {
            id,
            exit: (),
            _turn: turn,
        }))
    }

    fn publish_cancel<'turn>(
        &mut self,
        index: &mut ContentIndex,
        _turn: TurnScope<'turn>,
        boundary: Boundary,
        plan: ContentCancellation<'turn>,
    ) {
        self.settle(index, plan.id, boundary, None);
    }

    /// Replacement, explicit cancellation and execution consume one exact
    /// Slot link. Only the verified commit may change the publication.
    fn settle(
        &mut self,
        index: &mut ContentIndex,
        id: DecisionId,
        boundary: Boundary,
        commit: Option<CareResult>,
    ) {
        assert_eq!(self.pending(index.scope()), Some(id));
        if let Some(next) = index.settle(id, boundary, self.publication, commit) {
            self.publication = Some(next.local(index.scope()));
        }
        self.prepared = None;
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/hold/content.rs"]
pub(super) mod tests;
