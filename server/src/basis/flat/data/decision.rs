//! One Slot decides what may change. The original decision survives
//! independently in Flat history until exact acknowledgement.
use super::{
    CareResult, ContentError, ContentEvidenceBinding, Data, Evidence, FlatId, HeldAt,
    LocalPublication, Phase, Publication, index::ContentIndex,
};
use crate::basis::{
    cage::consent::IssueId,
    cell::CarePhase,
    flat::{TurnAccess, TurnScope},
};
use crate::{
    basis::cell::{CareId, grip},
    utils::identity::treaty::Key,
};
use core::num::NonZeroU64;
use limen_treaty::model::PageOffset;

pub type Version = NonZeroU64;

/// An issued position in the original Flat's content history.
pub type DecisionId = super::super::identity::Id<Key<FlatId>>;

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

/// Only a prepared position can depend on the old residence and bind
/// evidence. Its terminal form keeps just the request and the chosen outcome.
#[derive(Clone, Copy)]
enum State {
    Prepared {
        original: Option<LocalPublication>,
        issue: IssueId,
    },
    Cancelled,
    Committed,
}

// Both independent histories know their original Flat. The maintenance
// round identifies the Cell. Neither history may consult a reused Slot,
// Cell, issuer or receiver when reconstructing the request.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Terms {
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

    pub(super) fn spec(self, flat: FlatId) -> Spec {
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

pub struct Record {
    terms: Terms,
    state: State,
}

impl Record {
    pub(super) fn pending_slot(&self, flat: FlatId) -> Option<HeldAt> {
        matches!(self.state, State::Prepared { .. }).then(|| HeldAt::at(flat, self.terms.slot))
    }

    fn pending(
        &self,
        id: DecisionId,
        boundary: Boundary,
        publication: Option<LocalPublication>,
    ) -> Result<ContentEvidenceBinding, ContentError> {
        let spec = self.terms.spec(id.key().scope());
        match self.state {
            State::Prepared { original, issue }
                if spec.boundary == boundary && original == publication =>
            {
                Ok(ContentEvidenceBinding {
                    id,
                    terms: self.terms,
                    issue,
                })
            }
            _ => Err(ContentError::Scope),
        }
    }

    fn committed(&self, id: DecisionId) -> DecisionState {
        match self.terms.action {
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

    /// Closing bars reopening even before the original preparation has
    /// been consumed by cancellation or acknowledgement.
    fn effective(&self, phase: Phase) -> State {
        match self.state {
            State::Prepared { .. }
                if phase != Phase::Living && self.terms.action.result() == CareResult::Opened =>
            {
                State::Cancelled
            }
            state => state,
        }
    }

    pub(super) fn observed(&self, id: DecisionId, phase: Phase) -> Decision {
        let state = match self.effective(phase) {
            State::Committed => self.committed(id),
            State::Cancelled => DecisionState::Cancelled,
            State::Prepared { .. } => DecisionState::Prepared,
        };
        Decision {
            id,
            spec: self.terms.spec(id.key().scope()),
            state,
        }
    }
}

/// The plan must be consumed under the same protection as its checks.
pub(super) struct ContentPreparation<'held> {
    _turn: TurnScope<'held>,
    terms: Terms,
    original: Option<LocalPublication>,
    previous: Option<DecisionId>,
}

/// The original decision keeps its immutable terms through this Turn.
/// Cancellation conveys no permission to publish a content result.
pub(in crate::basis::flat) struct Settlement<'turn, Exit> {
    id: DecisionId,
    exit: Exit,
    _turn: TurnScope<'turn>,
}

pub(super) type ContentCommit<'turn> = Settlement<'turn, CareResult>;
pub(in crate::basis::flat) type ContentCancellation<'turn> = Settlement<'turn, ()>;

type Admission<'turn> = Result<ContentCommit<'turn>, ContentError>;

impl ContentCommit<'_> {
    pub(super) fn result(&self) -> CareResult {
        self.exit
    }
}

impl ContentEvidenceBinding {
    /// Resolve the actual receiver before looking up the Slot again. Only
    /// the check of that same binding can authorize a commit in this Turn.
    pub(super) fn resolve<'turn>(
        self,
        held: &mut TurnAccess<'turn>,
        proof: &Evidence,
        boundary: Boundary,
        stable: CarePhase,
    ) -> Result<
        impl FnOnce(&ContentIndex, &Data, Phase, CareResult) -> Admission<'turn> + use<'turn>,
        ContentError,
    > {
        self.check_evidence(held, proof)?;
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
            if record.terms.action.admit(phase, data.publication)? != exit {
                return Err(ContentError::Action);
            }
            Ok(Settlement {
                id: self.id,
                exit,
                _turn: turn,
            })
        })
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
    pub(super) fn plan_prepare<'turn>(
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
            if matches!(record.effective(phase), State::Prepared { .. }) {
                return Err(ContentError::Busy);
            }
            // Only the now-effectively-cancelled original preparation may
            // be superseded. Acknowledgment detaches its exact Slot link.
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
    pub(super) fn publish_prepared<'turn>(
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
        let id = index.publish_decision(Record {
            terms,
            state: State::Prepared {
                original: plan.original,
                issue,
            },
        });
        self.prepared = Some(id.local());
        ContentEvidenceBinding { id, terms, issue }
    }

    /// Commit together with the Cell gate, Slot disposition or removal,
    /// return position where applicable, and the original request result.
    pub(super) fn publish_commit<'turn>(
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
    pub(in crate::basis::flat) fn plan_cancel<'turn>(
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

    pub(super) fn publish_cancel<'turn>(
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
        let record = index.original_mut(id);
        let expected = record
            .pending(id, boundary, self.publication)
            .expect("original preparation");
        record.state = if let Some(commit) = commit {
            assert_eq!(commit, expected.terms.action.result());
            if let DecisionState::Restored(publication) | DecisionState::Resumed(publication) =
                record.committed(id)
            {
                self.publication = Some(publication.local(id.key().scope()));
            }
            State::Committed
        } else {
            State::Cancelled
        };
        self.prepared = None;
    }
}

impl ContentIndex {
    pub(super) fn evidence(
        &self,
        id: DecisionId,
        phase: Phase,
    ) -> Result<ContentEvidenceBinding, ContentError> {
        let record = self.original(id)?;
        let State::Prepared { issue, .. } = record.effective(phase) else {
            return Err(ContentError::Action);
        };
        Ok(ContentEvidenceBinding {
            id,
            terms: record.terms,
            issue,
        })
    }
}
