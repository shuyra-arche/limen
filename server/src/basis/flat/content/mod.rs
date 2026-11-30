//! Flat-owned prepared content decisions and independently retained history.
//!
//! Only the Flat transaction uses this index, under the original Flat Turn.
//! The transaction must resolve the actual source authority, role and request,
//! prepare any evidence delivery, and validate the original Cell/Holding and
//! current control before committing a plan. An identity, snapshot or plan
//! returned here confers no authority on its own.

use core::{
    marker::PhantomData,
    num::{NonZeroU64, NonZeroUsize},
};

use crate::{
    basis::{
        cell::{AccessId, MaintenanceId, MaintenancePhase},
        pend::{
            self,
            first_issue::{self, IssueId},
        },
    },
    metal::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        sync::treaty::TurnAccess,
    },
};

use super::{FlatId, HeldAt, Phase};

mod confirmation;
mod disposition;
mod recoverable;

pub use confirmation::{ContentConfirmation, ContentConfirmationReceipt};
pub(super) use recoverable::{DELETE_POSITION, Disposition};
pub use recoverable::{
    RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoveryConsent, RecoveryHolding, RecoveryIssue,
    RecoveryIssuer, RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryReference,
    RecoveryRole,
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

pub type ContentEvidenceIssue = first_issue::FirstIssue<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceIssuer = first_issue::Issuer<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceOffer = first_issue::Offer<FlatId, ContentEvidencePermit, 1>;
pub type ContentEvidenceReceiver = first_issue::FirstReceiver<FlatId, ContentEvidencePermit>;
pub type ContentEvidenceConsent = first_issue::Consent<FlatId, ContentEvidencePermit>;
pub type ContentEvidence = first_issue::Holding<FlatId, ContentEvidencePermit>;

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

/// A bounded scan position in one exact Recoverable Flat generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentHistoryCursor {
    flat: FlatId,
    next: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentHistoryDiscovery {
    Found {
        decision: ContentDecision,
        next: ContentHistoryCursor,
    },
    Continue(ContentHistoryCursor),
    Complete,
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
    held: HeldAt,
    disposition: ContentDisposition,
    prepared: Option<ContentDecisionId>,
}

impl ContentHolding {
    pub(super) fn candidate(held: HeldAt) -> Self {
        Self {
            held,
            disposition: ContentDisposition::Candidate,
            prepared: None,
        }
    }

    pub(super) fn disposition(&self) -> ContentDisposition {
        self.disposition
    }
}

struct Record {
    decision: ContentDecision,
    original: ContentDisposition,
    issue: IssueId,
}

impl Record {
    fn evidence(&self) -> ContentEvidenceBinding {
        ContentEvidenceBinding {
            id: self.decision.id,
            spec: self.decision.spec,
            issue: self.issue,
        }
    }

    fn observed(&self, phase: Phase) -> ContentDecision {
        let mut decision = self.decision;
        if decision.state == ContentState::Prepared
            && phase != Phase::Open
            && matches!(
                decision.spec.action,
                ContentAction::Restore(_) | ContentAction::Resume(_)
            )
        {
            // The same Flat close that ends new publication cancels these
            // decisions. No scan of unrelated Holding or history is needed.
            decision.state = ContentState::Cancelled;
        }
        decision
    }
}

pub struct ContentStorage<const CAPACITY: usize> {
    records: [Entry<Record>; CAPACITY],
}

impl<const CAPACITY: usize> ContentStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            records: [const { Entry::EMPTY }; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for ContentStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct ContentIndex {
    flat: FlatId,
    records: GenerationTable<'static, FlatId, Record>,
    retained: usize,
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentPreparation {
    spec: ContentSpec,
    original: ContentDisposition,
    previous: Option<ContentDecisionId>,
    cancel: Option<ContentDecisionId>,
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentCommit<'held> {
    decision: ContentDecision,
    original: ContentDisposition,
    evidence: ResolvedContentEvidence<'held>,
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentCancellation(ContentDecision);

impl ContentIndex {
    pub(super) fn new<const CAPACITY: usize>(
        flat: FlatId,
        storage: &'static mut ContentStorage<CAPACITY>,
    ) -> Result<Self, ContentError> {
        if CAPACITY == 0 {
            return Err(ContentError::Capacity);
        }
        Ok(Self {
            flat,
            records: GenerationTable::new(flat, &mut storage.records)
                .map_err(|_| ContentError::Capacity)?,
            retained: 0,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.retained == 0
    }

    fn check_holding(
        &self,
        holding: &ContentHolding,
        boundary: ContentBoundary,
    ) -> Result<(), ContentError> {
        if holding.held != boundary.held
            || boundary.held.flat != self.flat
            || boundary.held.holding.0.scope() != self.flat
        {
            return Err(ContentError::Scope);
        }
        Ok(())
    }

    fn check_stable(spec: ContentSpec, phase: MaintenancePhase) -> Result<(), ContentError> {
        if phase
            != (MaintenancePhase::Quiescent {
                after: spec.boundary.after,
            })
        {
            return Err(ContentError::Scope);
        }
        Ok(())
    }

    fn original(&self, id: ContentDecisionId) -> Result<&Record, ContentError> {
        if id.0.scope() != self.flat {
            return Err(ContentError::Scope);
        }
        self.records.get(id.0).ok_or(ContentError::Gone)
    }

    fn change_state(&mut self, id: ContentDecisionId, state: ContentState) {
        let record = self
            .records
            .get_mut(id.0)
            .expect("preflighted content decision");
        assert_eq!(record.decision.state, ContentState::Prepared);
        record.decision.state = state;
    }

    /// The actual Cell phase must have been read for the supplied exact
    /// maintenance identity under the same joint protection.
    pub(super) fn plan_prepare(
        &self,
        holding: &ContentHolding,
        phase: Phase,
        stable: MaintenancePhase,
        spec: ContentSpec,
    ) -> Result<ContentPreparation, ContentError> {
        self.check_holding(holding, spec.boundary)?;
        Self::check_stable(spec, stable)?;
        let original = holding.disposition();
        admit_action(phase, original, spec.action)?;
        let previous = holding.prepared;
        let cancel = match previous.and_then(|id| self.records.get(id.0)) {
            Some(record) if record.observed(phase).state == ContentState::Prepared => {
                return Err(ContentError::Busy);
            }
            Some(record) if record.decision.state == ContentState::Prepared => {
                Some(record.decision.id)
            }
            _ => None,
        };
        self.records.check_reserve(1).map_err(|error| match error {
            ReserveError::IdentityExhausted => ContentError::Exhausted,
            _ => ContentError::Capacity,
        })?;
        Ok(ContentPreparation {
            spec,
            original,
            previous,
            cancel,
        })
    }

    /// Publish with the original trusted source's result and evidence role.
    /// All other involved owners must already have preflighted their writes.
    pub(super) fn publish_prepared(
        &mut self,
        holding: &mut ContentHolding,
        plan: ContentPreparation,
        issue: IssueId,
    ) -> ContentDecisionId {
        assert_eq!(holding.held, plan.spec.boundary.held);
        assert_eq!(holding.disposition(), plan.original);
        assert_eq!(holding.prepared, plan.previous);
        let reservation = self
            .records
            .reserve()
            .expect("preflighted content capacity");
        if let Some(cancel) = plan.cancel {
            self.change_state(cancel, ContentState::Cancelled);
        }
        let id = ContentDecisionId(reservation.key());
        let record = Record {
            original: plan.original,
            issue,
            decision: ContentDecision {
                id,
                spec: plan.spec,
                state: ContentState::Prepared,
            },
        };
        assert!(self.records.publish(reservation, record).is_ok());
        self.retained += 1;
        holding.prepared = Some(id);
        id
    }

    /// Resolve the exact evidence before any real Cell/Open/Release write.
    pub(super) fn plan_commit<'held>(
        &self,
        holding: &ContentHolding,
        phase: Phase,
        stable: MaintenancePhase,
        boundary: ContentBoundary,
        id: ContentDecisionId,
        exit: ContentExit,
        evidence: ResolvedContentEvidence<'held>,
    ) -> Result<ContentCommit<'held>, ContentError> {
        self.check_holding(holding, boundary)?;
        let record = self.original(id)?;
        let mut decision = record.observed(phase);
        if decision.spec.boundary != boundary
            || holding.prepared != Some(id)
            || holding.disposition() != record.original
            || evidence.original != record.evidence()
        {
            return Err(ContentError::Scope);
        }
        Self::check_stable(decision.spec, stable)?;
        if decision.state != ContentState::Prepared
            || admit_action(phase, record.original, decision.spec.action)? != exit
        {
            return Err(ContentError::Action);
        }
        decision.state = match decision.spec.action {
            ContentAction::Preserve(version) => ContentState::Preserved(version),
            ContentAction::Restore(version) => ContentState::Restored(ContentPublication {
                decision: id,
                version,
            }),
            ContentAction::Resume(version) => ContentState::Resumed(ContentPublication {
                decision: id,
                version,
            }),
            ContentAction::Discard => ContentState::Discarded,
        };
        Ok(ContentCommit {
            decision,
            original: record.original,
            evidence,
        })
    }

    /// Commit together with the Cell gate, Holding disposition or removal,
    /// return position where applicable, and the original request result.
    pub(super) fn publish_commit(&mut self, holding: &mut ContentHolding, plan: ContentCommit<'_>) {
        let decision = plan.decision;
        assert_eq!(holding.held, decision.spec.boundary.held);
        assert_eq!(holding.disposition(), plan.original);
        assert_eq!(holding.prepared, Some(decision.id));
        assert!(
            self.original(decision.id)
                .is_ok_and(|record| record.evidence() == plan.evidence.original)
        );
        self.change_state(decision.id, decision.state);
        holding.prepared = None;
        if let ContentState::Restored(publication) | ContentState::Resumed(publication) =
            decision.state
        {
            holding.disposition = ContentDisposition::Resident(publication);
        }
    }

    /// A new exception, withdrawal or end of the old round invalidates an
    /// exact prepared decision in the same transaction as the Cell change.
    pub(super) fn plan_cancel(
        &self,
        holding: &ContentHolding,
        boundary: ContentBoundary,
    ) -> Result<Option<ContentCancellation>, ContentError> {
        self.check_holding(holding, boundary)?;
        let Some(record) = holding.prepared.and_then(|id| self.records.get(id.0)) else {
            // A close may already have made the decision terminal and its
            // reader acknowledged history; the exact old id is then inert.
            return Ok(None);
        };
        if record.decision.spec.boundary != boundary || record.original != holding.disposition() {
            return Err(ContentError::Scope);
        }
        Ok(Some(ContentCancellation(record.decision)))
    }

    pub(super) fn publish_cancel(
        &mut self,
        holding: &mut ContentHolding,
        plan: ContentCancellation,
    ) {
        let decision = plan.0;
        assert_eq!(holding.held, decision.spec.boundary.held);
        assert_eq!(holding.prepared, Some(decision.id));
        self.change_state(decision.id, ContentState::Cancelled);
        holding.prepared = None;
    }

    /// Observe the original history with the caller's independently
    /// validated same-source authority. Current Holding lookup is unnecessary.
    pub(super) fn inspect(
        &self,
        id: ContentDecisionId,
        phase: Phase,
    ) -> Result<ContentDecision, ContentError> {
        Ok(self.original(id)?.observed(phase))
    }

    pub(super) fn discover(
        &self,
        cursor: Option<ContentHistoryCursor>,
        budget: NonZeroUsize,
        phase: Phase,
    ) -> Result<ContentHistoryDiscovery, ContentError> {
        const MAX_SLOTS: usize = 16;
        let capacity = self.records.capacity();
        let cursor = cursor.unwrap_or(ContentHistoryCursor {
            flat: self.flat,
            next: 0,
        });
        if cursor.flat != self.flat || cursor.next > capacity {
            return Err(ContentError::Scope);
        }
        let end = cursor
            .next
            .saturating_add(budget.get().min(MAX_SLOTS))
            .min(capacity);
        for index in cursor.next..end {
            if let Some((_, record)) = self.records.published_at(index) {
                return Ok(ContentHistoryDiscovery::Found {
                    decision: record.observed(phase),
                    next: ContentHistoryCursor {
                        next: index + 1,
                        ..cursor
                    },
                });
            }
        }
        Ok(if end == capacity {
            ContentHistoryDiscovery::Complete
        } else {
            ContentHistoryDiscovery::Continue(ContentHistoryCursor {
                next: end,
                ..cursor
            })
        })
    }

    pub(super) fn evidence(
        &self,
        id: ContentDecisionId,
    ) -> Result<ContentEvidenceBinding, ContentError> {
        let record = self.original(id)?;
        if record.decision.state != ContentState::Prepared {
            return Err(ContentError::Action);
        }
        Ok(record.evidence())
    }

    /// Read the result of the exact request whose retained outcome supplied
    /// this id. Replaying the result does not reissue evidence or act again.
    #[cfg(test)]
    pub(super) fn replay(
        &self,
        id: ContentDecisionId,
        spec: ContentSpec,
        phase: Phase,
    ) -> Result<ContentDecision, ContentError> {
        let decision = self.inspect(id, phase)?;
        if decision.spec != spec {
            return Err(ContentError::Scope);
        }
        Ok(decision)
    }

    pub(super) fn acknowledge(
        &mut self,
        expected: ContentDecision,
        phase: Phase,
    ) -> Result<(), ContentError> {
        let original = self.inspect(expected.id, phase)?;
        if original.state == ContentState::Prepared {
            return Err(ContentError::Busy);
        }
        if original != expected {
            return Err(ContentError::Scope);
        }
        self.records
            .detach(expected.id.0)
            .expect("validated content history");
        let (reclamation, _) = self
            .records
            .reclaim(expected.id.0)
            .expect("detached content history");
        self.records
            .release(reclamation)
            .expect("settled content history");
        self.retained -= 1;
        Ok(())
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
