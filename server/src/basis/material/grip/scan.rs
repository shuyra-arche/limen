//! Bounded discovery of original uses under a closed general admission gate.
use super::{Consumer, Id, Owner};
use crate::utils::index::{Cursor, Discovery};
use core::ops::ControlFlow::{Break, Continue};

use crate::basis::material::care::CareId;
use crate::basis::{
    cell::CellId,
    material::{CellStorage, Error, State, TurnMode},
};

/// Found identifies an adopted use, which stays at this cursor until its
/// consumer accepts the handoff. End of the pass does not prove all
/// accepted hardware effects have completed.
pub type Step = Discovery<(Consumer, Id)>;

#[derive(Clone, Copy)]
enum Gate {
    Shut(Cursor<CellId>),
    Care(CareId),
}

/// An exact discovery position over the original Cell's registrations.
/// Permanent closure is restartable; temporary closure keeps its one
/// persistent cursor in the actual Cell maintenance round.
#[must_use]
pub struct Scan {
    slot: &'static CellStorage,
    gate: Gate,
}

impl Scan {
    pub(in crate::basis::material) fn new(
        cell: CellId,
        slot: &'static CellStorage,
    ) -> Result<Self, Error> {
        let cursor = Self {
            slot,
            gate: Gate::Shut(Cursor::start(cell)),
        };
        slot.0.acquire(|state| cursor.next(state).map(|_| ()))??;
        Ok(cursor)
    }

    pub(in crate::basis) fn maintaining(
        id: CareId,
        slot: &'static CellStorage,
        held: &mut crate::basis::material::TurnAccess<'_>,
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
            Gate::Shut(cursor) => cursor.scope(),
            Gate::Care(id) => id.cell,
        }
    }

    fn next(&self, state: &State) -> Result<usize, Error> {
        let cell = self.cell();
        if !cell.names_storage(self.slot) || state.generation != Some(cell.generation) {
            return Err(Error::Scope);
        }
        let record = state.general()?.record()?;
        match self.gate {
            Gate::Shut(cursor) if record.admission.is_shut() => Ok(cursor.position()),
            Gate::Shut(_) => Err(Error::Access),
            Gate::Care(id) => {
                let (_, maintenance) = record
                    .admission
                    .current()
                    .filter(|(generation, _)| *generation == id.generation())
                    .ok_or(Error::Scope)?;
                maintenance.discovery_position()
            }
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
        match &mut self.gate {
            Gate::Shut(cursor) => {
                cursor.advance();
            }
            Gate::Care(id) => {
                state
                    .general_mut()?
                    .record_mut()?
                    .admission
                    .original(id.generation())?
                    .acknowledge_discovery(position)?;
            }
        }
        Ok(())
    }

    fn position<'a>(
        &self,
        state: &'a State,
        next: usize,
    ) -> Result<Discovery<(Id, &'a Owner)>, Error> {
        let store = &state.general()?.grips;
        if next >= store.capacity() {
            return Ok(Discovery::End);
        }
        let Some((key, record)) = store.entries.published_at(next) else {
            return Ok(Discovery::More);
        };
        // next() checked both the enclosing slot and the Cell generation
        // under this protection. The table supplies the original use key.
        Ok(Discovery::Found((
            Id(key.in_scope(self.cell())),
            &record.owner,
        )))
    }

    /// Cancel a real unaccepted preparation or discover an accepted
    /// consumer. Keep the cursor at its exact position until the original
    /// consumer jointly takes the retirement responsibility.
    /// Busy or a failed cancellation does not skip the original record.
    pub fn advance(&mut self, mode: TurnMode) -> Result<Step, Error> {
        let slot = self.slot;
        let action = slot.0.acquire(|state| {
            let index = self.next(state)?;
            Ok::<_, Error>(match self.position(state, index)? {
                Discovery::End => Break(Step::End),
                Discovery::More => {
                    self.step(state, index)?;
                    Break(Step::More)
                }
                Discovery::Found((access, Owner::Palm { receiver, .. })) => {
                    Continue((*receiver, access))
                }
                Discovery::Found((access, Owner::Consumer(consumer))) => {
                    Break(Step::Found((*consumer, access)))
                }
            })
        })??;
        let (receiver, access) = match action {
            Break(observation) => return Ok(observation),
            Continue(original) => original,
        };
        // Drop the Cell Turn before cancellation. If someone already
        // cancelled it, recheck absence at the same position on retry.
        receiver.cancel(access, mode)?;
        slot.0
            .acquire(|state| self.step(state, access.0.slot().index()))??;
        Ok(Step::More)
    }

    pub(crate) fn slot(&self) -> &'static CellStorage {
        self.slot
    }

    /// The original Cell and consumer are jointly protected. Confirm that
    /// this exact discovered use still belongs to that consumer; an empty
    /// position in the same closed generation is already settled.
    pub(crate) fn check_consumer(
        &self,
        held: &mut crate::basis::material::CellTurn<'_>,
        consumer: Consumer,
        access: Id,
    ) -> Result<bool, Error> {
        let index = access.0.slot().index();
        if !core::ptr::eq(held.slot, self.slot)
            || access.0.scope() != self.cell()
            || index != self.next(held.state)?
        {
            return Err(Error::Scope);
        }
        match self.position(held.state, index)? {
            Discovery::More => Ok(false),
            Discovery::Found((id, Owner::Consumer(original)))
                if *original == consumer && id == access =>
            {
                Ok(true)
            }
            _ => Err(Error::Scope),
        }
    }

    /// Called only after the original joint consumer handoff or proof
    /// of absence. Not a public cursor skip.
    pub(crate) fn acknowledge(
        &mut self,
        held: &mut crate::basis::material::CellTurn<'_>,
        access: Id,
    ) {
        self.step(held.state, access.0.slot().index())
            .expect("original jointly validated discovery position");
    }
}
