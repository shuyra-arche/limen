//! Retained decisions, bounded discovery and exact acknowledgement.
#[cfg(test)]
use super::ContentSpec;
use super::{
    ContentDecision, ContentDecisionId, ContentError, ContentIndex, ContentState, FlatId, Phase,
};
use core::num::NonZeroUsize;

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

impl ContentIndex {
    /// Observe the original history with the caller's independently
    /// validated same-source authority. Current Holding lookup is unnecessary.
    pub(in crate::basis::flat::content) fn inspect(
        &self,
        id: ContentDecisionId,
        phase: Phase,
    ) -> Result<ContentDecision, ContentError> {
        Ok(self.original(id)?.observed(id, phase))
    }

    pub(in crate::basis::flat::content) fn discover(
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
            if let Some((key, record)) = self.records.published_at(index) {
                return Ok(ContentHistoryDiscovery::Found {
                    decision: record.observed(ContentDecisionId(key), phase),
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

    /// Read the result of the exact request whose retained outcome supplied
    /// this id. Replaying the result does not reissue evidence or act again.
    #[cfg(test)]
    pub(in crate::basis::flat::content) fn replay(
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

    pub(in crate::basis::flat::content) fn acknowledge(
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
