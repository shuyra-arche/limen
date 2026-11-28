//! Bounded discovery of the original uses after permanent Cell closure.

use super::{
    AccessId, AccessOwner, AccessPhase, AccessPreparation, Admission, CellConstruction, CellId,
    CellSlot, Error, OrdinaryAccesses, Role, State, TurnMode,
};

/// A single original position is examined per discovery step. End means
/// the pass has handed off or cancelled its remaining uses, not that
/// all accepted hardware effects have completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessDiscovery {
    More,
    #[cfg(limen_cooperative)]
    Mapping {
        mapping: crate::basis::nest::MappingId,
        access: AccessId,
    },
    End,
}

enum Position {
    Empty,
    Prepared(&'static AccessPreparation, AccessId),
    #[cfg(limen_cooperative)]
    Mapping {
        mapping: crate::basis::nest::MappingId,
        access: AccessId,
    },
    End,
}

/// A restartable pass over the actual permanently closed Cell's AccessStore.
/// It is tied to the original Cell generation, and does not own any
/// accepted use. A lost cursor can be restarted; no duty is erased.
#[must_use]
pub struct AccessCursor {
    cell: CellId,
    slot: &'static CellSlot,
    next: usize,
}

impl CellConstruction {
    /// Discover the original accepted and prepared uses without reopening
    /// physical admission or relying on the first holding remaining live.
    pub fn closed_accesses(&self, id: CellId) -> Result<AccessCursor, Error> {
        let slot = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell.slot()))??;
        AccessCursor::new(id, slot)
    }
}

impl AccessCursor {
    pub(super) fn new(cell: CellId, slot: &'static CellSlot) -> Result<Self, Error> {
        let cursor = Self { cell, slot, next: 0 };
        slot.0.acquire(|state| cursor.store(state).map(|_| ()))??;
        Ok(cursor)
    }

    fn store<'a>(&self, state: &'a mut State) -> Result<&'a mut OrdinaryAccesses, Error> {
        if state.generation != Some(self.cell.generation) {
            return Err(Error::Scope);
        }
        let record = state.cell.as_ref().ok_or(Error::Scope)?;
        if record.role != Role::Ordinary {
            return Err(Error::Scope);
        }
        if record.admission != Admission::Shut {
            return Err(Error::Access);
        }
        state.accesses.ordinary()
    }

    fn position(&self, state: &mut State) -> Result<Position, Error> {
        let store = self.store(state)?;
        if self.next >= store.entries.capacity() {
            return Ok(Position::End);
        }
        let Some((key, record)) = store.entries.published_at(self.next) else {
            return Ok(Position::Empty);
        };
        if record.id.0.scope() != self.cell
            || record.id.0.slot() != key.slot()
            || record.id.0.generation() != key.generation()
        {
            return Err(Error::Scope);
        }
        match (record.phase, record.owner) {
            (AccessPhase::Prepared, AccessOwner::Preparation(receiver)) => {
                Ok(Position::Prepared(receiver, record.id))
            }
            #[cfg(limen_cooperative)]
            (AccessPhase::Accepted, AccessOwner::Mapping(mapping)) => Ok(Position::Mapping {
                mapping,
                access: record.id,
            }),
            _ => Err(Error::Access),
        }
    }

    /// Cancel a real unaccepted preparation or discover an accepted
    /// Mapping. In the latter case keep the cursor at its exact position
    /// until the original Nest jointly takes the retirement responsibility.
    /// Busy or a failed cancellation does not skip the original record.
    pub fn advance(&mut self, mode: TurnMode) -> Result<AccessDiscovery, Error> {
        let position = self.slot.0.acquire(|state| self.position(state))??;
        match position {
            Position::End => Ok(AccessDiscovery::End),
            Position::Empty => {
                self.next += 1;
                Ok(AccessDiscovery::More)
            }
            Position::Prepared(receiver, access) => {
                // No lock crosses into the actual receiving position.
                // If it was already cancelled, retry the same position;
                // its absence under the original generation advances it.
                receiver.cancel(access, mode)?;
                self.next += 1;
                Ok(AccessDiscovery::More)
            }
            #[cfg(limen_cooperative)]
            Position::Mapping { mapping, access } => {
                Ok(AccessDiscovery::Mapping { mapping, access })
            }
        }
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn slot(&self) -> &'static CellSlot {
        self.slot
    }

    /// The original Cell and Nest are jointly protected. Confirm that
    /// this exact discovered use still belongs to that Mapping; an empty
    /// position in the same closed generation is already settled.
    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn check_mapping(
        &self,
        held: &mut super::CellTurn<'_>,
        mapping: crate::basis::nest::MappingId,
        access: AccessId,
    ) -> Result<bool, Error> {
        if !core::ptr::eq(held.slot, self.slot)
            || access.0.scope() != self.cell
            || access.0.slot().index() != self.next
        {
            return Err(Error::Scope);
        }
        match self.position(held.state)? {
            Position::Empty => Ok(false),
            Position::Mapping {
                mapping: original,
                access: id,
            } if original == mapping && id == access => Ok(true),
            _ => Err(Error::Scope),
        }
    }

    /// Called only after the original joint Nest/Cell handoff or proof
    /// of absence. Not a public cursor skip.
    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn acknowledge(&mut self) {
        self.next += 1;
    }
}
