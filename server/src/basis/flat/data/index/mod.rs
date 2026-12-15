//! Bounded positions and retained history under the original Flat Turn.
#[cfg(test)]
use super::Spec;
use super::{
    Boundary, ContentError, Decision, DecisionId, DecisionState, FlatId, HeldAt, Phase,
    decision::Record,
};
use crate::utils::identity::treaty::{Entry, GenerationTable, Reservation, ReserveError};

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
    flat: FlatId,
    records: GenerationTable<'static, FlatId, Record>,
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
    // under the Flat Turn. Data need not store a second HeldAt.
    pub(super) fn check_boundary(
        &self,
        held: HeldAt,
        boundary: Boundary,
    ) -> Result<(), ContentError> {
        if held != boundary.held || !held.in_scope(self.flat) {
            return Err(ContentError::Scope);
        }
        Ok(())
    }

    pub(super) fn original(&self, id: DecisionId) -> Result<&Record, ContentError> {
        if id.0.scope() != self.flat {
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

    pub(super) fn reserve(&mut self) -> Reservation<FlatId> {
        self.records
            .reserve()
            .expect("preflighted content capacity")
    }

    pub(super) fn publish(&mut self, reservation: Reservation<FlatId>, record: Record) {
        assert!(self.records.publish(reservation, record).is_ok());
        self.retained += 1;
    }
}
