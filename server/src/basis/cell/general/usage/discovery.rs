//! Bounded discovery of original uses under a closed general admission gate.
use super::record::UseState;
use crate::utils::index::{Cursor, Discovery};
use core::ops::ControlFlow::{Break, Continue};

use crate::basis::cell::care::CareId;
use crate::basis::cell::{
    Admission, CellId, CellStorage, Error, State, TurnMode, UseConsumer, UseId,
};

/// Found identifies an adopted use, which stays at this cursor until its
/// consumer accepts the handoff. End of the pass does not prove all
/// accepted hardware effects have completed.
pub type UseDiscovery = Discovery<(UseConsumer, UseId)>;

#[derive(Clone, Copy)]
enum Gate {
    Shut(Cursor<CellId>),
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
            gate: Gate::Shut(Cursor::start(cell)),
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
        match (self.gate, record.admission.state) {
            (Gate::Shut(cursor), Admission::Shut) => Ok(cursor.position()),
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
        match &mut self.gate {
            Gate::Shut(cursor) => {
                cursor.advance();
            }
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

    fn position<'a>(
        &self,
        state: &'a State,
        next: usize,
    ) -> Result<Discovery<(UseId, &'a UseState)>, Error> {
        let store = &state.general()?.uses;
        if next >= store.capacity() {
            return Ok(Discovery::End);
        }
        let Some((key, record)) = store.entries.published_at(next) else {
            return Ok(Discovery::More);
        };
        // next() checked both the enclosing slot and the Cell generation
        // under this protection. The table supplies the original use key.
        Ok(Discovery::Found((
            UseId(key.in_scope(self.cell())),
            &record.state,
        )))
    }

    /// Cancel a real unaccepted preparation or discover an accepted
    /// consumer. Keep the cursor at its exact position until the original
    /// consumer jointly takes the retirement responsibility.
    /// Busy or a failed cancellation does not skip the original record.
    pub fn advance(&mut self, mode: TurnMode) -> Result<UseDiscovery, Error> {
        let slot = self.slot;
        let action = slot.0.acquire(|state| {
            let index = self.next(state)?;
            Ok::<_, Error>(match self.position(state, index)? {
                Discovery::End => Break(UseDiscovery::End),
                Discovery::More => {
                    self.step(state, index)?;
                    Break(UseDiscovery::More)
                }
                Discovery::Found((access, UseState::Issued { receiver, .. })) => {
                    Continue((*receiver, access))
                }
                Discovery::Found((access, UseState::Adopted(consumer))) => {
                    Break(UseDiscovery::Found((*consumer, access)))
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
        Ok(UseDiscovery::More)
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
            Discovery::More => Ok(false),
            Discovery::Found((id, UseState::Adopted(original)))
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
        held: &mut crate::basis::cell::CellTurn<'_>,
        access: UseId,
    ) {
        self.step(held.state, access.0.slot().index())
            .expect("original jointly validated discovery position");
    }
}
