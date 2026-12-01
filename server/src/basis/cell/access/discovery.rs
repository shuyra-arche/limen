//! Bounded discovery of original uses under a closed ordinary admission gate.

#[cfg(limen_cooperative)]
use super::super::AccessConsumer;
#[cfg(any(limen_cooperative, test))]
use super::super::maintenance::{MaintenanceId, MaintenancePhase};
use super::super::{
    AccessId, AccessPreparation, AccessState, Admission, CellId, CellOrigin, CellSlot, Error, Role,
    State, TurnMode,
};

/// A single original position is examined per discovery step. End means
/// the pass has handed off or cancelled its remaining uses, not that
/// all accepted hardware effects have completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessDiscovery {
    More,
    #[cfg(limen_cooperative)]
    Accepted {
        consumer: AccessConsumer,
        access: AccessId,
    },
    End,
}

enum Position {
    Empty,
    Prepared(&'static AccessPreparation, AccessId),
    #[cfg(limen_cooperative)]
    Accepted {
        consumer: AccessConsumer,
        access: AccessId,
    },
    End,
}

#[derive(Clone, Copy)]
enum Gate {
    Shut {
        next: usize,
    },
    #[cfg(any(limen_cooperative, test))]
    Maintenance(MaintenanceId),
}

/// An exact discovery position over the original Cell's AccessStore.
/// Permanent closure is restartable; temporary closure keeps its one
/// persistent cursor in the actual Cell maintenance round.
#[must_use]
pub struct AccessCursor {
    cell: CellId,
    slot: &'static CellSlot,
    gate: Gate,
}

impl CellOrigin {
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
    pub(in crate::basis::cell) fn new(
        cell: CellId,
        slot: &'static CellSlot,
    ) -> Result<Self, Error> {
        let cursor = Self {
            cell,
            slot,
            gate: Gate::Shut { next: 0 },
        };
        slot.0.acquire(|state| cursor.next(state).map(|_| ()))??;
        Ok(cursor)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn maintaining(
        id: MaintenanceId,
        slot: &'static CellSlot,
        held: &mut super::super::TurnAccess<'_>,
    ) -> Result<Self, Error> {
        let cursor = Self {
            cell: id.cell,
            slot,
            gate: Gate::Maintenance(id),
        };
        cursor.next(held.access(&slot.0).expect("original Cell"))?;
        Ok(cursor)
    }

    fn next(&self, state: &State) -> Result<usize, Error> {
        if self.cell.slot != core::ptr::from_ref(self.slot).addr()
            || state.generation != Some(self.cell.generation)
        {
            return Err(Error::Scope);
        }
        let record = state.cell.as_ref().ok_or(Error::Scope)?;
        if record.role != Role::Ordinary {
            return Err(Error::Scope);
        }
        match (self.gate, record.admission) {
            (Gate::Shut { next }, Admission::Shut) => Ok(next),
            #[cfg(any(limen_cooperative, test))]
            (Gate::Maintenance(id), Admission::Maintaining(maintenance))
                if maintenance.id == id =>
            {
                match maintenance.phase {
                    MaintenancePhase::Draining { next } => Ok(next),
                    _ => Err(Error::Access),
                }
            }
            #[cfg(any(limen_cooperative, test))]
            (Gate::Maintenance(_), _) => Err(Error::Scope),
            _ => Err(Error::Access),
        }
    }

    // Every acknowledged maintenance position is updated under the same
    // Cell Turn. A second cursor that already settled this item cannot
    // skip the next one, even if a cancellation ran outside this Turn.
    fn step(&mut self, state: &mut State, position: usize) -> Result<(), Error> {
        let next = self.next(state)?;
        if next > position {
            return Ok(());
        }
        if next != position {
            return Err(Error::Scope);
        }
        let next = next.checked_add(1).expect("bounded AccessStore cursor");
        match &mut self.gate {
            Gate::Shut { next: current } => *current = next,
            #[cfg(any(limen_cooperative, test))]
            Gate::Maintenance(_) => {
                let Admission::Maintaining(maintenance) =
                    &mut state.cell.as_mut().expect("live Cell").admission
                else {
                    unreachable!("validated maintenance cursor");
                };
                maintenance.phase = MaintenancePhase::Draining { next };
            }
        }
        Ok(())
    }

    fn position(&self, state: &mut State) -> Result<Position, Error> {
        let next = self.next(state)?;
        let store = state.accesses.ordinary()?;
        if next >= store.entries.capacity() {
            return Ok(Position::End);
        }
        let Some((key, record)) = store.entries.published_at(next) else {
            return Ok(Position::Empty);
        };
        if record.id.0.scope() != self.cell
            || record.id.0.slot() != key.slot()
            || record.id.0.generation() != key.generation()
        {
            return Err(Error::Scope);
        }
        match record.state {
            AccessState::Prepared { receiver, .. } => Ok(Position::Prepared(receiver, record.id)),
            #[cfg(limen_cooperative)]
            AccessState::Accepted(consumer) => Ok(Position::Accepted {
                consumer,
                access: record.id,
            }),
            #[cfg(all(test, not(limen_cooperative)))]
            AccessState::Accepted(_) => Err(Error::Access),
        }
    }

    /// Cancel a real unaccepted preparation or discover an accepted
    /// consumer. Keep the cursor at its exact position until the original
    /// consumer jointly takes the retirement responsibility.
    /// Busy or a failed cancellation does not skip the original record.
    pub fn advance(&mut self, mode: TurnMode) -> Result<AccessDiscovery, Error> {
        let slot = self.slot;
        let (index, position) = slot.0.acquire(|state| {
            let index = self.next(state)?;
            let position = self.position(state)?;
            if matches!(position, Position::Empty) {
                self.step(state, index)?;
            }
            Ok::<_, Error>((index, position))
        })??;
        match position {
            Position::End => Ok(AccessDiscovery::End),
            Position::Empty => Ok(AccessDiscovery::More),
            Position::Prepared(receiver, access) => {
                // No lock crosses into the actual receiving position.
                // If it was already cancelled, retry the same position;
                // its absence under the original generation advances it.
                receiver.cancel(access, mode)?;
                slot.0.acquire(|state| self.step(state, index))??;
                Ok(AccessDiscovery::More)
            }
            #[cfg(limen_cooperative)]
            Position::Accepted { consumer, access } => {
                Ok(AccessDiscovery::Accepted { consumer, access })
            }
        }
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn slot(&self) -> &'static CellSlot {
        self.slot
    }

    /// The original Cell and consumer are jointly protected. Confirm that
    /// this exact discovered use still belongs to that consumer; an empty
    /// position in the same closed generation is already settled.
    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn check_consumer(
        &self,
        held: &mut super::super::CellTurn<'_>,
        consumer: AccessConsumer,
        access: AccessId,
    ) -> Result<bool, Error> {
        if !core::ptr::eq(held.slot, self.slot)
            || access.0.scope() != self.cell
            || access.0.slot().index() != self.next(held.state)?
        {
            return Err(Error::Scope);
        }
        match self.position(held.state)? {
            Position::Empty => Ok(false),
            Position::Accepted {
                consumer: original,
                access: id,
            } if original == consumer && id == access => Ok(true),
            _ => Err(Error::Scope),
        }
    }

    /// Called only after the original joint consumer handoff or proof
    /// of absence. Not a public cursor skip.
    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn acknowledge(
        &mut self,
        held: &mut super::super::CellTurn<'_>,
        access: AccessId,
    ) {
        self.step(held.state, access.0.slot().index())
            .expect("original jointly validated discovery position");
    }
}
