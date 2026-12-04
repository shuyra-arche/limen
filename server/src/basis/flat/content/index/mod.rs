//! Bounded decision storage and history under the original Flat Turn.

use crate::{
    basis::{cell::MaintenancePhase, pend::first_issue::IssueId},
    metal::identity::treaty::{Entry, GenerationTable, ReserveError},
};

use super::{
    ContentAction, ContentBoundary, ContentDecision, ContentDecisionId, ContentDisposition,
    ContentError, ContentEvidenceBinding, ContentExit, ContentHolding, ContentPublication,
    ContentSpec, ContentState, FlatId, HeldAt, Phase, ResolvedContentEvidence, admit_action,
};

use crate::basis::flat::FlatTurn;

mod history;
pub use history::{ContentHistoryCursor, ContentHistoryDiscovery};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Prepared,
    Cancelled,
    Committed,
}

struct Record {
    spec: ContentSpec,
    original: ContentDisposition,
    issue: IssueId,
    state: State,
}

impl Record {
    fn evidence(&self, id: ContentDecisionId) -> ContentEvidenceBinding {
        ContentEvidenceBinding {
            id,
            spec: self.spec,
            issue: self.issue,
        }
    }

    fn committed(&self, id: ContentDecisionId) -> ContentState {
        match self.spec.action {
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
        }
    }

    fn observed(&self, id: ContentDecisionId, phase: Phase) -> ContentDecision {
        let state = match self.state {
            State::Committed => self.committed(id),
            State::Cancelled => ContentState::Cancelled,
            State::Prepared
                if phase != Phase::Open
                    && matches!(
                        self.spec.action,
                        ContentAction::Restore(_) | ContentAction::Resume(_)
                    ) =>
            {
                ContentState::Cancelled
            }
            State::Prepared => ContentState::Prepared,
        };
        ContentDecision {
            id,
            spec: self.spec,
            state,
        }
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

pub(in crate::basis::flat) struct ContentIndex {
    flat: FlatId,
    records: GenerationTable<'static, FlatId, Record>,
    retained: usize,
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentPreparation<'held> {
    _turn: FlatTurn<'held>,
    spec: ContentSpec,
    original: ContentDisposition,
    previous: Option<ContentDecisionId>,
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentCommit<'held> {
    decision: ContentDecision,
    original: ContentDisposition,
    evidence: ResolvedContentEvidence<'held>,
}

impl ContentCommit<'_> {
    pub(super) fn releases(&self) -> bool {
        matches!(
            self.decision.state,
            ContentState::Preserved(_) | ContentState::Discarded
        )
    }
}

/// The plan must be consumed under the same protection as its checks.
pub(in crate::basis::flat) struct ContentCancellation<'held>(
    ContentDecisionId,
    ContentBoundary,
    FlatTurn<'held>,
);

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

    pub(in crate::basis::flat) fn is_empty(&self) -> bool {
        self.retained == 0
    }

    // The supplied identity comes from lookup of the exact original Holding
    // under the Flat Turn. ContentHolding need not store a second HeldAt.
    fn check_boundary(&self, held: HeldAt, boundary: ContentBoundary) -> Result<(), ContentError> {
        if held != boundary.held || !held.in_scope(self.flat) {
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

    fn change_state(&mut self, id: ContentDecisionId, state: State) {
        let record = self
            .records
            .get_mut(id.0)
            .expect("preflighted content decision");
        assert_eq!(record.state, State::Prepared);
        record.state = state;
    }

    /// The actual Cell phase must have been read for the supplied exact
    /// maintenance identity under the same joint protection.
    pub(super) fn plan_prepare<'turn>(
        &self,
        turn: FlatTurn<'turn>,
        held: HeldAt,
        holding: &ContentHolding,
        phase: Phase,
        stable: MaintenancePhase,
        spec: ContentSpec,
    ) -> Result<ContentPreparation<'turn>, ContentError> {
        self.check_boundary(held, spec.boundary)?;
        Self::check_stable(spec, stable)?;
        let original = holding.disposition();
        admit_action(phase, original, spec.action)?;
        let previous = holding.prepared;
        if let Some(id) = previous {
            let record = self.original(id)?;
            if record.spec.boundary != spec.boundary
                || record.original != original
                || record.state != State::Prepared
            {
                return Err(ContentError::Scope);
            }
            if record.observed(id, phase).state == ContentState::Prepared {
                return Err(ContentError::Busy);
            }
            // Only the now-effectively-cancelled original preparation may
            // be superseded. Acknowledgment detaches its exact Holding link.
        }
        self.records.check_reserve(1).map_err(|error| match error {
            ReserveError::IdentityExhausted => ContentError::Exhausted,
            _ => ContentError::Capacity,
        })?;
        Ok(ContentPreparation {
            _turn: turn,
            spec,
            original,
            previous,
        })
    }

    /// Publish with the original trusted source's result and evidence role.
    /// All other involved owners must already have preflighted their writes.
    pub(super) fn publish_prepared<'turn>(
        &mut self,
        _turn: FlatTurn<'turn>,
        held: HeldAt,
        holding: &mut ContentHolding,
        plan: ContentPreparation<'turn>,
        issue: IssueId,
    ) -> ContentDecisionId {
        assert_eq!(held, plan.spec.boundary.held);
        assert_eq!(holding.disposition(), plan.original);
        assert_eq!(holding.prepared, plan.previous);
        let reservation = self
            .records
            .reserve()
            .expect("preflighted content capacity");
        if let Some(cancel) = plan.previous {
            self.change_state(cancel, State::Cancelled);
        }
        let id = ContentDecisionId(reservation.key());
        let record = Record {
            original: plan.original,
            issue,
            spec: plan.spec,
            state: State::Prepared,
        };
        assert!(self.records.publish(reservation, record).is_ok());
        self.retained += 1;
        holding.prepared = Some(id);
        id
    }

    /// Resolve the exact evidence before any real Cell/Open/Release write.
    pub(super) fn plan_commit<'held>(
        &self,
        held: HeldAt,
        holding: &ContentHolding,
        phase: Phase,
        stable: MaintenancePhase,
        boundary: ContentBoundary,
        id: ContentDecisionId,
        exit: ContentExit,
        evidence: ResolvedContentEvidence<'held>,
    ) -> Result<ContentCommit<'held>, ContentError> {
        self.check_boundary(held, boundary)?;
        let record = self.original(id)?;
        let mut decision = record.observed(id, phase);
        if decision.spec.boundary != boundary
            || holding.prepared != Some(id)
            || holding.disposition() != record.original
            || evidence.original != record.evidence(id)
        {
            return Err(ContentError::Scope);
        }
        Self::check_stable(decision.spec, stable)?;
        if decision.state != ContentState::Prepared
            || admit_action(phase, record.original, decision.spec.action)? != exit
        {
            return Err(ContentError::Action);
        }
        decision.state = record.committed(id);
        Ok(ContentCommit {
            decision,
            original: record.original,
            evidence,
        })
    }

    /// Commit together with the Cell gate, Holding disposition or removal,
    /// return position where applicable, and the original request result.
    pub(super) fn publish_commit<'turn>(
        &mut self,
        _turn: FlatTurn<'turn>,
        held: HeldAt,
        holding: &mut ContentHolding,
        plan: ContentCommit<'turn>,
    ) {
        let decision = plan.decision;
        assert_eq!(held, decision.spec.boundary.held);
        assert_eq!(holding.disposition(), plan.original);
        assert_eq!(holding.prepared, Some(decision.id));
        assert!(
            self.original(decision.id)
                .is_ok_and(|record| record.evidence(decision.id) == plan.evidence.original)
        );
        self.change_state(decision.id, State::Committed);
        holding.prepared = None;
        if let ContentState::Restored(publication) | ContentState::Resumed(publication) =
            decision.state
        {
            holding.disposition = ContentDisposition::Resident(publication);
        }
    }

    /// A new exception, withdrawal or end of the old round invalidates an
    /// exact prepared decision in the same transaction as the Cell change.
    pub(in crate::basis::flat) fn plan_cancel<'turn>(
        &self,
        turn: FlatTurn<'turn>,
        held: HeldAt,
        holding: &ContentHolding,
        boundary: ContentBoundary,
    ) -> Result<Option<ContentCancellation<'turn>>, ContentError> {
        self.check_boundary(held, boundary)?;
        let Some(id) = holding.prepared else {
            return Ok(None);
        };
        let record = self.original(id)?;
        if record.spec.boundary != boundary
            || record.original != holding.disposition()
            || record.state != State::Prepared
        {
            return Err(ContentError::Scope);
        }
        Ok(Some(ContentCancellation(id, boundary, turn)))
    }

    pub(super) fn publish_cancel<'turn>(
        &mut self,
        _turn: FlatTurn<'turn>,
        held: HeldAt,
        holding: &mut ContentHolding,
        plan: ContentCancellation<'turn>,
    ) {
        let ContentCancellation(id, boundary, _) = plan;
        assert_eq!(held, boundary.held);
        assert_eq!(holding.prepared, Some(id));
        self.change_state(id, State::Cancelled);
        holding.prepared = None;
    }

    pub(super) fn evidence(
        &self,
        id: ContentDecisionId,
        phase: Phase,
    ) -> Result<ContentEvidenceBinding, ContentError> {
        let record = self.original(id)?;
        if record.observed(id, phase).state != ContentState::Prepared {
            return Err(ContentError::Action);
        }
        Ok(record.evidence(id))
    }
}
