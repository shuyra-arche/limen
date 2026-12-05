//! Physical ownership and exact access registration.
//! Ordinary RAM construction and dedicated Internal table pages share the
//! same physical instance identity and source ownership.

use core::{fmt, ptr};

use limen_treaty::model::{ByteOffset, ByteRange, PhysicalRange};

use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    memory::{
        access::treaty::ram::{MappedRange, RetainedRange},
        allocator::treaty::{Allocation, AllocationId, MappedStorage, Retired},
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend::{self, LeafAuthorization, initial::Handle};

mod identity;
pub use identity::{CellId, CellRegion};
mod ordinary;
use ordinary::{Admission, OrdinaryMaterial, OrdinaryRecord, OrdinarySlot};
pub mod table;
use crate::metal::identity::treaty::Slot;
use table::TableSlot;

struct State {
    generation: Option<Generation>,
    body: SlotBody,
}

enum SlotBody {
    Ordinary(OrdinarySlot),
    Table(TableSlot),
}

impl State {
    fn is_live(&self) -> bool {
        match &self.body {
            SlotBody::Ordinary(slot) => slot.record.is_some(),
            SlotBody::Table(slot) => slot.record.is_some(),
        }
    }

    fn ordinary(&self) -> Result<&OrdinarySlot, Error> {
        match &self.body {
            SlotBody::Ordinary(slot) => Ok(slot),
            SlotBody::Table(_) => Err(Error::Scope),
        }
    }

    fn ordinary_mut(&mut self) -> Result<&mut OrdinarySlot, Error> {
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
pub struct CellSlot(TurnLock<State>);

pub(crate) struct CellTurn<'held> {
    slot: &'held CellSlot,
    state: &'held mut State,
}

impl CellSlot {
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
        storage: &'static mut AccessStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        Ok(Self(TurnLock::new(State {
            generation: None,
            body: SlotBody::Ordinary(OrdinarySlot {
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
pub(in crate::basis) struct CellRef {
    slot: &'static CellSlot,
    id: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
}

/// The sole disposition right for the original physical instance.
/// A prepaid return, when present, travels with this linear material.
#[must_use]
pub(crate) struct Cell {
    reference: CellRef,
    returning: Option<&'static CellReturn>,
}

/// Linear evidence of the registered use, independent of its issuing permit.
#[must_use]
pub(crate) struct CellAccess {
    id: AccessId,
}

impl CellRef {
    pub(in crate::basis) fn slot(self) -> &'static CellSlot {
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
    fn new(reference: CellRef) -> Self {
        Self {
            reference,
            returning: None,
        }
    }

    pub(crate) fn slot(&self) -> &'static CellSlot {
        self.reference.slot
    }

    pub(crate) fn id(&self) -> CellId {
        self.reference.id
    }

    pub(crate) fn allocation(&self) -> AllocationId {
        self.reference.allocation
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
pub(super) mod conversion;
mod disposition;
pub(super) mod maintenance;
pub use access::{AccessCursor, AccessDiscovery};
pub use access::{CellPermit, PhysicalGrant, derive_access};
pub use disposition::CellReturn;
pub use maintenance::MaintenanceObservation;
pub(in crate::basis) use maintenance::{ControlRef, MaintenanceExit};
pub use maintenance::{MaintenanceId, MaintenanceMode, MaintenancePhase};

mod access;
pub use access::AccessConsumer;
pub(crate) use access::Audience;
pub use access::PreparationSource;
pub use access::{AccessId, AccessPreparation, AccessRequest, AccessStorage, Rights};
use access::{AccessPhase, AccessRecord, AccessState, OrdinaryAccesses};
mod publication;
pub use publication::{CellObject, CellPublicationId, PrivateCell};
mod origin;
use construction::OrdinaryPublication;
pub use origin::CellOrigin;
use origin::Construction;
pub mod direct;
pub(crate) use access::{AcceptedAccess, PreparedAccess};

#[cfg(test)]
#[path = "../../../tests/basis/cell.rs"]
mod tests;
