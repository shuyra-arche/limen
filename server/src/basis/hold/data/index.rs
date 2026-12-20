//! Bounded positions and retained history under the original Flat Turn.
use super::{
    Boundary, CareResult, ContentError, ContentEvidenceBinding, Decision, DecisionId,
    DecisionState, FlatId, HeldAt, IssueId, LocalPublication, Phase, Publication, Terms,
};
use crate::utils::identity::treaty::{GenerationTable, ReserveError, TableStorage};

use crate::utils::index::{Cursor, Discovery};
use core::num::NonZeroUsize;

/// The constructor requires at least one decision position.
pub type ContentStorage<const N: usize> = TableStorage<Record, N>;

// No private reservation or detached decision survives the Flat Turn.
pub(in crate::basis::hold) type ContentIndex = GenerationTable<'static, FlatId, Record>;

/// Only a prepared position can depend on the old residence and bind
/// evidence. Its terminal form keeps just the request and the chosen outcome.
enum State {
    Prepared {
        original: Option<LocalPublication>,
        issue: IssueId,
    },
    Cancelled,
    Committed,
}

pub struct Record {
    terms: Terms,
    state: State,
}

impl Record {
    fn pending_slot(&self, flat: FlatId) -> Option<HeldAt> {
        matches!(self.state, State::Prepared { .. }).then(|| HeldAt::at(flat, self.terms.slot))
    }

    pub(super) fn pending(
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

    // Retirement blocks opening before cancellation has consumed the
    // original link. Observing this condition must never detach the Slot.
    pub(super) fn live_issue(&self, phase: Phase) -> Option<IssueId> {
        let State::Prepared { issue, .. } = self.state else {
            return None;
        };
        (phase == Phase::Living || self.terms.action.exit() == CareResult::Released)
            .then_some(issue)
    }

    fn observed(&self, id: DecisionId, phase: Phase) -> Decision {
        Decision {
            id,
            spec: self.terms.spec(id.key().scope()),
            state: match self.state {
                State::Committed => self.terms.action.committed(id),
                State::Prepared { .. } if self.live_issue(phase).is_some() => {
                    DecisionState::Prepared
                }
                State::Prepared { .. } | State::Cancelled => DecisionState::Cancelled,
            },
        }
    }
}

impl ContentIndex {
    pub(super) fn evidence(
        &self,
        id: DecisionId,
        phase: Phase,
    ) -> Result<ContentEvidenceBinding, ContentError> {
        let record = self.original(id)?;
        let Some(issue) = record.live_issue(phase) else {
            return Err(ContentError::Action);
        };
        Ok(ContentEvidenceBinding {
            id,
            terms: record.terms,
            issue,
        })
    }

    // The supplied identity comes from lookup of the exact original Slot
    // under the Flat Turn. Data need not store a second HeldAt.
    pub(super) fn check_boundary(
        &self,
        held: HeldAt,
        boundary: Boundary,
    ) -> Result<(), ContentError> {
        if held != boundary.held || held.flat() != self.scope() {
            return Err(ContentError::Scope);
        }
        Ok(())
    }

    pub(super) fn original(&self, id: DecisionId) -> Result<&Record, ContentError> {
        if id.key().scope() != self.scope() {
            return Err(ContentError::Scope);
        }
        self.get(id.key()).ok_or(ContentError::Gone)
    }

    pub(super) fn check_capacity(&self) -> Result<(), ContentError> {
        self.check_reserve(1).map_err(|error| match error {
            ReserveError::IdentityExhausted => ContentError::Exhausted,
            _ => ContentError::Capacity,
        })
    }

    /// Capacity is preflighted under the same Flat Turn. A reservation
    /// has no independent lifetime or identity outside this publication.
    pub(super) fn publish_decision(
        &mut self,
        terms: Terms,
        original: Option<LocalPublication>,
        issue: IssueId,
    ) -> ContentEvidenceBinding {
        let record = Record {
            terms,
            state: State::Prepared { original, issue },
        };
        let reservation = self.reserve().expect("preflighted content capacity");
        let id = DecisionId::issued(reservation.key());
        assert!(self.publish(reservation, record).is_ok());
        ContentEvidenceBinding { id, terms, issue }
    }

    /// Only Open publishes a new Resident. Return it by the same rule
    /// used for replay, even when the old and new versions are equal.
    pub(super) fn settle(
        &mut self,
        id: DecisionId,
        boundary: Boundary,
        publication: Option<LocalPublication>,
        commit: Option<CareResult>,
    ) -> Option<Publication> {
        let record = self
            .get_mut(id.key())
            .expect("preflighted content decision");
        let original = record
            .pending(id, boundary, publication)
            .expect("original preparation");
        let Some(exit) = commit else {
            record.state = State::Cancelled;
            return None;
        };
        let action = original.terms.action;
        assert_eq!(action.exit(), exit);
        record.state = State::Committed;
        match action.committed(id) {
            DecisionState::Restored(next) | DecisionState::Resumed(next) => Some(next),
            _ => None,
        }
    }
}

/// A bounded scan position in one exact Recoverable Flat generation.
pub type ContentHistoryCursor = Cursor<FlatId>;
pub type ContentHistoryDiscovery = Discovery<Decision>;

impl ContentIndex {
    /// Observe the original history with the caller's independently
    /// validated same-source authority. Current Slot lookup is unnecessary.
    pub(super) fn inspect(&self, id: DecisionId, phase: Phase) -> Result<Decision, ContentError> {
        Ok(self.original(id)?.observed(id, phase))
    }

    pub(super) fn discover(
        &self,
        cursor: &mut Option<ContentHistoryCursor>,
        budget: NonZeroUsize,
        phase: Phase,
    ) -> Result<ContentHistoryDiscovery, ContentError> {
        const MAX_SLOTS: usize = 16;
        let capacity = self.capacity();
        let scan = cursor.get_or_insert_with(|| Cursor::start(self.scope()));
        if scan.scope() != self.scope() || scan.position() > capacity {
            return Err(ContentError::Scope);
        }
        let remaining = capacity - scan.position();
        for _ in 0..remaining.min(budget.get()).min(MAX_SLOTS) {
            if let Some((key, record)) = self.published_at(scan.advance()) {
                return Ok(Discovery::Found(
                    record.observed(DecisionId::issued(key), phase),
                ));
            }
        }
        if scan.position() == capacity {
            *cursor = None;
            Ok(Discovery::End)
        } else {
            Ok(Discovery::More)
        }
    }

    /// Only a preparation cancelled by the Flat gate can still have a
    /// Slot link. A settled record is independent of the Slot and its reuse.
    pub(super) fn acknowledge(
        &mut self,
        expected: Decision,
        phase: Phase,
    ) -> Result<Option<HeldAt>, ContentError> {
        let original = self.inspect(expected.id, phase)?;
        if original.state == DecisionState::Prepared {
            return Err(ContentError::Busy);
        }
        if original != expected {
            return Err(ContentError::Scope);
        }
        // A closing Flat can report cancellation while the actual Slot
        // still refers to the preparation. Detach only that exact link.
        let record = self
            .remove_settled(expected.id.key())
            .expect("validated content history");
        Ok(record.pending_slot(self.scope()))
    }
}
