//! Retained decisions, bounded discovery and exact acknowledgement.
use super::{
    ContentError, ContentIndex, Decision, DecisionId, DecisionState, FlatId, HeldAt, Phase,
};
use core::num::NonZeroUsize;

use crate::utils::index::{Cursor, Discovery};

/// A bounded scan position in one exact Recoverable Flat generation.
pub type ContentHistoryCursor = Cursor<FlatId>;
pub type ContentHistoryDiscovery = Discovery<Decision>;

impl ContentIndex {
    /// Observe the original history with the caller's independently
    /// validated same-source authority. Current Slot lookup is unnecessary.
    pub(in crate::basis::flat::data) fn inspect(
        &self,
        id: DecisionId,
        phase: Phase,
    ) -> Result<Decision, ContentError> {
        Ok(self.original(id)?.observed(id, phase))
    }

    pub(in crate::basis::flat::data) fn discover(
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
    pub(in crate::basis::flat::data) fn acknowledge(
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
        let record = self
            .remove_settled(expected.id.key())
            .expect("validated content history");
        Ok(record.pending_slot(self.scope()))
    }
}
