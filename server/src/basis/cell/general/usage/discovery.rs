//! Bounded discovery of original uses under a closed general admission gate.
use super::record::UseState;

use crate::basis::cell::care::CareId;
use crate::basis::cell::{
    Admission, CellId, CellStorage, Error, State, TurnMode, UseConsumer, UseId, UseReceiver,
};

/// A single original position is examined per discovery step. End means
/// the pass has handed off or cancelled its remaining uses, not that
/// all accepted hardware effects have completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UseDiscovery {
    More,
    Accepted {
        consumer: UseConsumer,
        access: UseId,
    },
    End,
}

enum Position {
    Empty,
    Prepared(&'static UseReceiver, UseId),
    Accepted {
        consumer: UseConsumer,
        access: UseId,
    },
    End,
}

#[derive(Clone, Copy)]
enum Gate {
    Shut { cell: CellId, next: usize },
    Care(CareId),
}

/// An exact discovery position over the original Cell's AccessStore.
/// Permanent closure is restartable; temporary closure keeps its one
/// persistent cursor in the actual Cell maintenance round.
#[must_use]
pub struct UseCursor {
    slot: &'static CellStorage,
    gate: Gate,
}

impl UseCursor {
    pub(in crate::basis::cell) fn new(
        cell: CellId,
        slot: &'static CellStorage,
    ) -> Result<Self, Error> {
        let cursor = Self {
            slot,
            gate: Gate::Shut { cell, next: 0 },
        };
        slot.0.acquire(|state| cursor.next(state).map(|_| ()))??;
        Ok(cursor)
    }

    pub(in crate::basis) fn maintaining(
        id: CareId,
        slot: &'static CellStorage,
        held: &mut crate::basis::cell::TurnAccess<'_>,
    ) -> Result<Self, Error> {
        let cursor = Self {
            slot,
            gate: Gate::Care(id),
        };
        cursor.next(held.access(&slot.0).expect("original Cell"))?;
        Ok(cursor)
    }

    fn cell(&self) -> CellId {
        match self.gate {
            Gate::Shut { cell, .. } => cell,
            Gate::Care(id) => id.cell,
        }
    }

    fn next(&self, state: &State) -> Result<usize, Error> {
        let cell = self.cell();
        if cell.slot != core::ptr::from_ref(self.slot).addr()
            || state.generation != Some(cell.generation)
        {
            return Err(Error::Scope);
        }
        let record = state.general()?.record()?;
        match (self.gate, record.admission.state) {
            (Gate::Shut { next, .. }, Admission::Shut) => Ok(next),
            (Gate::Care(id), Admission::Maintaining(maintenance))
                if record.admission.generation == Some(id.round) =>
            {
                maintenance.discovery_position()
            }
            (Gate::Care(_), _) => Err(Error::Scope),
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
            Gate::Shut { next: current, .. } => *current = next,
            Gate::Care(_) => {
                let Admission::Maintaining(maintenance) =
                    &mut state.general_mut()?.record_mut()?.admission.state
                else {
                    unreachable!("validated maintenance cursor");
                };
                maintenance.acknowledge_discovery(position)?;
            }
        }
        Ok(())
    }

    fn position(&self, state: &State, next: usize) -> Result<Position, Error> {
        let store = &state.general()?.uses;
        if next >= store.capacity() {
            return Ok(Position::End);
        }
        let Some((key, record)) = store.published_at(next) else {
            return Ok(Position::Empty);
        };
        if record.id.0.scope() != self.cell()
            || record.id.0.slot() != key.slot()
            || record.id.0.generation() != key.generation()
        {
            return Err(Error::Scope);
        }
        match record.state {
            UseState::Issued { receiver, .. } => Ok(Position::Prepared(receiver, record.id)),
            UseState::Adopted(consumer) => Ok(Position::Accepted {
                consumer,
                access: record.id,
            }),
        }
    }

    /// Cancel a real unaccepted preparation or discover an accepted
    /// consumer. Keep the cursor at its exact position until the original
    /// consumer jointly takes the retirement responsibility.
    /// Busy or a failed cancellation does not skip the original record.
    pub fn advance(&mut self, mode: TurnMode) -> Result<UseDiscovery, Error> {
        let slot = self.slot;
        let (index, position) = slot.0.acquire(|state| {
            let index = self.next(state)?;
            let position = self.position(state, index)?;
            if matches!(position, Position::Empty) {
                self.step(state, index)?;
            }
            Ok::<_, Error>((index, position))
        })??;
        match position {
            Position::End => Ok(UseDiscovery::End),
            Position::Empty => Ok(UseDiscovery::More),
            Position::Prepared(receiver, access) => {
                // No lock crosses into the actual receiving position.
                // If it was already cancelled, retry the same position;
                // its absence under the original generation advances it.
                receiver.cancel(access, mode)?;
                slot.0.acquire(|state| self.step(state, index))??;
                Ok(UseDiscovery::More)
            }
            Position::Accepted { consumer, access } => {
                Ok(UseDiscovery::Accepted { consumer, access })
            }
        }
    }

    pub(crate) fn slot(&self) -> &'static CellStorage {
        self.slot
    }

    /// The original Cell and consumer are jointly protected. Confirm that
    /// this exact discovered use still belongs to that consumer; an empty
    /// position in the same closed generation is already settled.
    pub(crate) fn check_consumer(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        consumer: UseConsumer,
        access: UseId,
    ) -> Result<bool, Error> {
        let index = access.0.slot().index();
        if !core::ptr::eq(held.slot, self.slot)
            || access.0.scope() != self.cell()
            || index != self.next(held.state)?
        {
            return Err(Error::Scope);
        }
        match self.position(held.state, index)? {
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
    pub(crate) fn acknowledge(
        &mut self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        access: UseId,
    ) {
        self.step(held.state, access.0.slot().index())
            .expect("original jointly validated discovery position");
    }
}
