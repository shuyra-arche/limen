//! One Slot decides what may change. The original decision survives
//! independently in Flat history until exact acknowledgement.
use super::{
    ContentError, ContentEvidenceBinding, ContentExit, Data, FlatId, HeldAt, Phase, Publication,
    Residence, ResolvedContentEvidence, index::ContentIndex,
};
use crate::basis::{cage::consent::IssueId, cell::CarePhase, flat::FlatTurn};
use crate::{
    basis::cell::{CareId, UseId},
    utils::identity::treaty::Key,
};
use core::num::NonZeroU64;

pub type Version = NonZeroU64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecisionId(pub(super) Key<FlatId>);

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
enum State {
    Prepared,
    Cancelled,
    Committed,
}

pub(super) struct Record {
    spec: Spec,
    original: Residence,
    issue: IssueId,
    state: State,
}

impl Record {
    fn evidence(&self, id: DecisionId) -> ContentEvidenceBinding {
        ContentEvidenceBinding {
            id,
            spec: self.spec,
            issue: self.issue,
        }
    }

    fn committed(&self, id: DecisionId) -> DecisionState {
        match self.spec.action {
            Action::Preserve(version) => DecisionState::Preserved(version),
            Action::Restore(version) => DecisionState::Restored(Publication {
                decision: id,
                version,
            }),
            Action::Resume(version) => DecisionState::Resumed(Publication {
                decision: id,
                version,
            }),
            Action::Discard => DecisionState::Discarded,
        }
    }

    pub(super) fn observed(&self, id: DecisionId, phase: Phase) -> Decision {
        let state = match self.state {
            State::Committed => self.committed(id),
            State::Cancelled => DecisionState::Cancelled,
            State::Prepared
                if phase != Phase::Living
                    && matches!(self.spec.action, Action::Restore(_) | Action::Resume(_)) =>
            {
                DecisionState::Cancelled
            }
            State::Prepared => DecisionState::Prepared,
        };
        Decision {
            id,
            spec: self.spec,
            state,
        }
    }
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentPreparation<'held> {
    _turn: FlatTurn<'held>,
    spec: Spec,
    original: Residence,
    previous: Option<DecisionId>,
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentCommit<'held> {
    decision: Decision,
    original: Residence,
    evidence: ResolvedContentEvidence<'held>,
}

impl ContentCommit<'_> {
    pub(super) fn release_boundary(&self) -> Boundary {
        assert!(matches!(
            self.decision.state,
            DecisionState::Preserved(_) | DecisionState::Discarded
        ));
        self.decision.spec.boundary
    }
}

/// The plan must be consumed under the same protection as its checks.
pub(in crate::basis::flat) struct ContentCancellation<'held>(DecisionId, Boundary, FlatTurn<'held>);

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
    pub(super) fn plan_prepare<'turn>(
        &self,
        index: &ContentIndex,
        turn: FlatTurn<'turn>,
        held: HeldAt,
        phase: Phase,
        stable: CarePhase,
        spec: Spec,
    ) -> Result<ContentPreparation<'turn>, ContentError> {
        index.check_boundary(held, spec.boundary)?;
        Self::check_stable(spec, stable)?;
        let original = self.disposition();
        original.admit(phase, spec.action)?;
        let previous = self.prepared;
        if let Some(id) = previous {
            let record = index.original(id)?;
            if record.spec.boundary != spec.boundary
                || record.original != original
                || record.state != State::Prepared
            {
                return Err(ContentError::Scope);
            }
            if record.observed(id, phase).state == DecisionState::Prepared {
                return Err(ContentError::Busy);
            }
            // Only the now-effectively-cancelled original preparation may
            // be superseded. Acknowledgment detaches its exact Slot link.
        }
        index.check_capacity()?;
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
        index: &mut ContentIndex,
        _turn: FlatTurn<'turn>,
        held: HeldAt,
        plan: ContentPreparation<'turn>,
        issue: IssueId,
    ) -> DecisionId {
        assert_eq!(held, plan.spec.boundary.held);
        assert_eq!(self.disposition(), plan.original);
        assert_eq!(self.prepared, plan.previous);
        let reservation = index.reserve();
        if let Some(cancel) = plan.previous {
            index.prepared_mut(cancel).state = State::Cancelled;
        }
        let id = DecisionId(reservation.key());
        let record = Record {
            original: plan.original,
            issue,
            spec: plan.spec,
            state: State::Prepared,
        };
        index.publish(reservation, record);
        self.prepared = Some(id);
        id
    }

    /// Resolve the exact evidence before any real Cell/Open/Release write.
    pub(super) fn plan_commit<'held>(
        &self,
        index: &ContentIndex,
        held: HeldAt,
        phase: Phase,
        stable: CarePhase,
        boundary: Boundary,
        id: DecisionId,
        exit: ContentExit,
        evidence: ResolvedContentEvidence<'held>,
    ) -> Result<ContentCommit<'held>, ContentError> {
        index.check_boundary(held, boundary)?;
        let record = index.original(id)?;
        let mut decision = record.observed(id, phase);
        if decision.spec.boundary != boundary
            || self.prepared != Some(id)
            || self.disposition() != record.original
            || evidence.original != record.evidence(id)
        {
            return Err(ContentError::Scope);
        }
        Self::check_stable(decision.spec, stable)?;
        if decision.state != DecisionState::Prepared
            || record.original.admit(phase, decision.spec.action)? != exit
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

    /// Commit together with the Cell gate, Slot disposition or removal,
    /// return position where applicable, and the original request result.
    pub(super) fn publish_commit<'turn>(
        &mut self,
        index: &mut ContentIndex,
        _turn: FlatTurn<'turn>,
        held: HeldAt,
        plan: ContentCommit<'turn>,
    ) {
        let decision = plan.decision;
        assert_eq!(held, decision.spec.boundary.held);
        assert_eq!(self.disposition(), plan.original);
        assert_eq!(self.prepared, Some(decision.id));
        assert!(
            index
                .original(decision.id)
                .is_ok_and(|record| record.evidence(decision.id) == plan.evidence.original)
        );
        index.prepared_mut(decision.id).state = State::Committed;
        self.prepared = None;
        if let DecisionState::Restored(publication) | DecisionState::Resumed(publication) =
            decision.state
        {
            self.disposition = Residence::Resident(publication);
        }
    }

    /// A new exception, withdrawal or end of the old round invalidates an
    /// exact prepared decision in the same transaction as the Cell change.
    pub(in crate::basis::flat) fn plan_cancel<'turn>(
        &self,
        index: &ContentIndex,
        turn: FlatTurn<'turn>,
        held: HeldAt,
        boundary: Boundary,
    ) -> Result<Option<ContentCancellation<'turn>>, ContentError> {
        index.check_boundary(held, boundary)?;
        let Some(id) = self.prepared else {
            return Ok(None);
        };
        let record = index.original(id)?;
        if record.spec.boundary != boundary
            || record.original != self.disposition()
            || record.state != State::Prepared
        {
            return Err(ContentError::Scope);
        }
        Ok(Some(ContentCancellation(id, boundary, turn)))
    }

    pub(super) fn publish_cancel<'turn>(
        &mut self,
        index: &mut ContentIndex,
        _turn: FlatTurn<'turn>,
        held: HeldAt,
        plan: ContentCancellation<'turn>,
    ) {
        let ContentCancellation(id, boundary, _) = plan;
        assert_eq!(held, boundary.held);
        assert_eq!(self.prepared, Some(id));
        index.prepared_mut(id).state = State::Cancelled;
        self.prepared = None;
    }
}

impl ContentIndex {
    fn prepared_mut(&mut self, id: DecisionId) -> &mut Record {
        let record = self.original_mut(id);
        assert_eq!(record.state, State::Prepared);
        record
    }

    pub(super) fn evidence(
        &self,
        id: DecisionId,
        phase: Phase,
    ) -> Result<ContentEvidenceBinding, ContentError> {
        let record = self.original(id)?;
        if record.observed(id, phase).state != DecisionState::Prepared {
            return Err(ContentError::Action);
        }
        Ok(record.evidence(id))
    }
}
