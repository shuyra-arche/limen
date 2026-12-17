//! Bounded positions and retained history under the original Flat Turn.
use super::{
    Boundary, ContentError, Decision, DecisionId, DecisionState, FlatId, HeldAt, Phase,
    decision::Record,
};
use crate::utils::identity::treaty::{Entry, GenerationTable, ReserveError};

mod history;
pub use history::{ContentHistoryCursor, ContentHistoryDiscovery};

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

// No private reservation or detached decision survives the Flat Turn.
pub(in crate::basis::flat) type ContentIndex = GenerationTable<'static, FlatId, Record>;

impl<const CAPACITY: usize> ContentStorage<CAPACITY> {
    pub(super) fn table(&'static mut self, flat: FlatId) -> Result<ContentIndex, ContentError> {
        if CAPACITY == 0 {
            return Err(ContentError::Capacity);
        }
        GenerationTable::new(flat, &mut self.records).map_err(|_| ContentError::Capacity)
    }
}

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
        if id.0.scope() != self.scope() {
            return Err(ContentError::Scope);
        }
        self.get(id.0).ok_or(ContentError::Gone)
    }

    pub(super) fn original_mut(&mut self, id: DecisionId) -> &mut Record {
        self.get_mut(id.0).expect("preflighted content decision")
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
        let id = DecisionId(reservation.key());
        assert!(self.publish(reservation, record).is_ok());
        id
    }
}
