//! Bounded positions and retained history under the original Flat Turn.
use super::{
    Boundary, ContentError, Decision, DecisionId, DecisionState, FlatId, HeldAt, Phase,
    decision::Record,
};
use crate::utils::identity::treaty::{GenerationTable, ReserveError, TableStorage};

mod history;
pub use history::{ContentHistoryCursor, ContentHistoryDiscovery};

/// The constructor requires at least one decision position.
pub type ContentStorage<const N: usize> = TableStorage<Record, N>;

// No private reservation or detached decision survives the Flat Turn.
pub(in crate::basis::flat) type ContentIndex = GenerationTable<'static, FlatId, Record>;

impl ContentIndex {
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

    pub(super) fn original_mut(&mut self, id: DecisionId) -> &mut Record {
        self.get_mut(id.key())
            .expect("preflighted content decision")
    }

    pub(super) fn check_capacity(&self) -> Result<(), ContentError> {
        self.check_reserve(1).map_err(|error| match error {
            ReserveError::IdentityExhausted => ContentError::Exhausted,
            _ => ContentError::Capacity,
        })
    }

    /// Capacity is preflighted under the same Flat Turn. A reservation
    /// has no independent lifetime or identity outside this publication.
    pub(super) fn publish_decision(&mut self, record: Record) -> DecisionId {
        let reservation = self.reserve().expect("preflighted content capacity");
        let id = DecisionId::issued(reservation.key());
        assert!(self.publish(reservation, record).is_ok());
        id
    }
}
