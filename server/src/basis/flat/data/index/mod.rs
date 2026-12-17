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

pub(in crate::basis::flat) struct ContentIndex {
    records: GenerationTable<'static, FlatId, Record>,
    // Constant-time emptiness projection. No reservation or detached
    // record survives a Turn, so this counts exactly the published entries.
    retained: usize,
}

impl ContentIndex {
    pub(super) fn new<const CAPACITY: usize>(
        flat: FlatId,
        storage: &'static mut ContentStorage<CAPACITY>,
    ) -> Result<Self, ContentError> {
        if CAPACITY == 0 {
            return Err(ContentError::Capacity);
        }
        Ok(Self {
            records: GenerationTable::new(flat, &mut storage.records)
                .map_err(|_| ContentError::Capacity)?,
            retained: 0,
        })
    }

    pub(in crate::basis::flat) fn is_empty(&self) -> bool {
        self.retained == 0
    }

    // The supplied identity comes from lookup of the exact original Slot
    // under the Flat Turn. Data need not store a second HeldAt.
    pub(super) fn check_boundary(
        &self,
        held: HeldAt,
        boundary: Boundary,
    ) -> Result<(), ContentError> {
        if held != boundary.held || !held.in_scope(self.records.scope()) {
            return Err(ContentError::Scope);
        }
        Ok(())
    }

    pub(super) fn original(&self, id: DecisionId) -> Result<&Record, ContentError> {
        if id.0.scope() != self.records.scope() {
            return Err(ContentError::Scope);
        }
        self.records.get(id.0).ok_or(ContentError::Gone)
    }

    pub(super) fn original_mut(&mut self, id: DecisionId) -> &mut Record {
        self.records
            .get_mut(id.0)
            .expect("preflighted content decision")
    }

    pub(super) fn check_capacity(&self) -> Result<(), ContentError> {
        self.records.check_reserve(1).map_err(|error| match error {
            ReserveError::IdentityExhausted => ContentError::Exhausted,
            _ => ContentError::Capacity,
        })
    }

    /// Capacity is preflighted under the same Flat Turn. A reservation
    /// has no independent lifetime or identity outside this publication.
    pub(super) fn publish(&mut self, record: Record) -> DecisionId {
        let reservation = self
            .records
            .reserve()
            .expect("preflighted content capacity");
        let id = DecisionId(reservation.key());
        assert!(self.records.publish(reservation, record).is_ok());
        self.retained += 1;
        id
    }
}
