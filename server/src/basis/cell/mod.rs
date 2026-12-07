//! Physical ownership and exact access registration.
//! Ordinary RAM construction and dedicated Internal table pages share the
//! same physical instance identity and source ownership.

use core::{fmt, ptr};

use limen_treaty::model::{ByteOffset, ByteRange, PhysicalRange};

use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    memory::{
        access::treaty::ram::{MappedRange, RetainedRange},
        allocator::treaty::{AllocationId, MappedStorage, Plot},
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend::{self, initial::Handle};

mod identity;
pub use identity::{CellId, Slice};
mod general;
use general::{Admission, GeneralRecord, GeneralStorage, Material as GeneralMaterial};
pub mod table;
use crate::metal::identity::treaty::Slot;
use table::TableSlot;

struct State {
    generation: Option<Generation>,
    body: SlotBody,
}

enum SlotBody {
    Ordinary(GeneralStorage),
    Table(TableSlot),
}

impl State {
    fn is_live(&self) -> bool {
        match &self.body {
            SlotBody::Ordinary(slot) => slot.record.is_some(),
            SlotBody::Table(slot) => slot.record.is_some(),
        }
    }

    fn ordinary(&self) -> Result<&GeneralStorage, Error> {
        match &self.body {
            SlotBody::Ordinary(slot) => Ok(slot),
            SlotBody::Table(_) => Err(Error::Scope),
        }
    }

    fn ordinary_mut(&mut self) -> Result<&mut GeneralStorage, Error> {
        match &mut self.body {
            SlotBody::Ordinary(slot) => Ok(slot),
            SlotBody::Table(_) => Err(Error::Scope),
        }
    }

    fn table_mut(&mut self) -> Result<&mut TableSlot, Error> {
        match &mut self.body {
            SlotBody::Table(slot) => Ok(slot),
            SlotBody::Ordinary(_) => Err(Error::Scope),
        }
    }
}

fn full_range(physical: PhysicalRange) -> ByteRange {
    ByteRange::new(ByteOffset::new(0), ByteOffset::new(physical.length().get()))
        .expect("nonempty physical range")
}

/// One stable physical instance position. Dedicated table access has one
/// inline record; ordinary Cell access capacity is supplied explicitly.
pub struct CellStorage(TurnLock<State>);

pub(crate) struct CellTurn<'held> {
    slot: &'held CellStorage,
    state: &'held mut State,
}

impl CellStorage {
    pub const fn for_table() -> Self {
        Self(TurnLock::new(State {
            generation: None,
            body: SlotBody::Table(TableSlot {
                record: None,
                access: None,
            }),
        }))
    }

    pub fn for_ordinary<const CAPACITY: usize>(
        storage: &'static mut UseStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        Ok(Self(TurnLock::new(State {
            generation: None,
            body: SlotBody::Ordinary(GeneralStorage {
                record: None,
                accesses: OrdinaryAccesses::new(storage)?,
            }),
        })))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("Cell storage");
    }

    pub(crate) fn locked<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> CellTurn<'a> {
        CellTurn {
            slot: self,
            state: held.access(&self.0).expect("planned original Cell"),
        }
    }

    pub(crate) fn together<'held, Owner>(
        &'held self,
        held: &'held mut TurnAccess<'_>,
        owner: &'held TurnLock<Owner>,
    ) -> (&'held mut Owner, CellTurn<'held>) {
        let (owner, state) = held
            .access_pair(owner, &self.0)
            .expect("original owner and Cell");
        (owner, CellTurn { slot: self, state })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Occupied,
    Capacity,
    Exhausted,
    Scope,
    Access,
    Shut,
    Pend(pend::Error),
    Cage(super::cage::Error),
    Acquire(TurnAcquireError),
}

impl From<super::cage::Error> for Error {
    fn from(error: super::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

/// Stable identity and geometry, not the physical disposition right.
#[derive(Clone, Copy)]
pub(in crate::basis) struct CellLocator {
    slot: &'static CellStorage,
    id: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
}

/// The sole disposition right for the original physical instance.
/// A prepaid return, when present, travels with this linear material.
#[must_use]
pub(crate) struct Cell {
    reference: CellLocator,
    returning: Option<&'static CellReturn>,
}

/// Linear evidence of the registered use, independent of its issuing permit.
#[must_use]
pub(crate) struct Use {
    id: UseId,
}

impl CellLocator {
    pub(in crate::basis) fn slot(self) -> &'static CellStorage {
        self.slot
    }

    pub(in crate::basis) fn id(self) -> CellId {
        self.id
    }

    fn allocation(self) -> AllocationId {
        self.allocation
    }

    pub(in crate::basis) fn physical(self) -> PhysicalRange {
        self.physical
    }

    fn state<'held>(self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        let state = &mut *held.state;
        if !ptr::eq(self.slot, held.slot)
            || state.generation != Some(self.id.generation)
            || !state.is_live()
        {
            return Err(Error::Scope);
        }
        Ok(state)
    }
}

impl Cell {
    fn new(reference: CellLocator) -> Self {
        Self {
            reference,
            returning: None,
        }
    }

    pub(crate) fn slot(&self) -> &'static CellStorage {
        self.reference.slot
    }

    pub(crate) fn id(&self) -> CellId {
        self.reference.id
    }

    pub(crate) fn allocation(&self) -> AllocationId {
        self.reference.allocation()
    }

    pub(crate) fn physical(&self) -> PhysicalRange {
        self.reference.physical
    }

    fn state<'held>(&self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        self.reference.state(held)
    }
}

pub(super) mod construction;
pub(in crate::basis) use construction::InitializedCell;
pub(super) mod care;
pub(super) mod conversion;
mod disposition;
pub use care::CareObservation;
pub(in crate::basis) use care::{CareExit, ControlRef};
pub use care::{CareId, CareMode, CarePhase};
pub use disposition::CellReturn;
pub(super) use usage::DeriveSeal;
pub use usage::{CellPermit, derive_access};
pub use usage::{UseCursor, UseDiscovery};

mod usage;
pub(crate) use usage::Audience;
pub use usage::UseConsumer;
use usage::{OrdinaryAccesses, UsePhase, UseRecord, UseState};
pub use usage::{Rights, UseId, UseReceiver, UseRequest, UseStorage};
mod publication;
use construction::OrdinaryPublication;
pub(super) use publication::IssueSeal;
pub use publication::{CellObject, CellPublicationId, PrivateCell};
pub mod direct;
pub(crate) use usage::{AdoptedUse, UseCandidate};

#[cfg(test)]
#[path = "../../../tests/basis/cell.rs"]
mod tests;
