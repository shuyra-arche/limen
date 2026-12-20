//! Physical ownership and exact access registration.
//! General RAM construction and dedicated Internal table pages share the
//! same physical instance identity and source ownership.

use core::{fmt, ptr};

use metal::model::{ByteRange, PhysicalRange};

use {
    crate::utils::{
        allocator::treaty::{AllocationId, MappedStorage, Plot},
        identity::treaty::{Generation, GenerationTable, Key, LocalPosition, ReserveError},
        sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::memory::access::treaty::ram::{MappedRange, RetainedRange},
};

use super::pend::{self, initial::Handle};

use super::cell::CellId;
use super::cell::{Cell, full_range};
use crate::utils::identity::treaty::Location;

mod general;
use general::{GeneralRecord, GeneralStorage, Material as GeneralMaterial};
pub mod table;
use crate::utils::identity::treaty::Slot;
use table::TableRecord;

type State = LocalPosition<SlotBody>;

enum SlotBody {
    General(GeneralStorage),
    Table(Option<TableRecord>),
}

impl State {
    fn is_live(&self) -> bool {
        match &self.state {
            SlotBody::General(slot) => slot.record.is_some(),
            SlotBody::Table(slot) => slot.is_some(),
        }
    }

    fn general(&self) -> Result<&GeneralStorage, Error> {
        match &self.state {
            SlotBody::General(slot) => Ok(slot),
            SlotBody::Table(_) => Err(Error::Scope),
        }
    }

    fn general_mut(&mut self) -> Result<&mut GeneralStorage, Error> {
        match &mut self.state {
            SlotBody::General(slot) => Ok(slot),
            SlotBody::Table(_) => Err(Error::Scope),
        }
    }

    fn table_mut(&mut self) -> Result<&mut Option<TableRecord>, Error> {
        match &mut self.state {
            SlotBody::Table(slot) => Ok(slot),
            SlotBody::General(_) => Err(Error::Scope),
        }
    }
}

/// One stable physical instance position. A table page has one dedicated
/// access phase. General Cell access capacity is supplied explicitly.
pub struct CellStorage(TurnLock<State>);

pub(crate) struct CellTurn<'held> {
    slot: &'held CellStorage,
    state: &'held mut State,
}

impl CellId {
    /// A receipt checks the original storage address even after reuse.
    /// Use a concrete argument so an iterator over references cannot
    /// accidentally compare the address of the reference itself.
    pub(in crate::basis) fn names_storage(self, storage: &CellStorage) -> bool {
        self.slot == ptr::from_ref(storage).addr()
    }
}

impl CellStorage {
    fn identity(&self, generation: Generation) -> CellId {
        CellId::at(self, generation)
    }

    pub const fn for_table() -> Self {
        Self(TurnLock::new(State {
            generation: None,
            audience: (),
            state: SlotBody::Table(None),
        }))
    }

    pub fn for_general<const CAPACITY: usize>(
        storage: &'static mut grip::Pool<CAPACITY>,
    ) -> Result<Self, Error> {
        Ok(Self(TurnLock::new(State {
            generation: None,
            audience: (),
            state: SlotBody::General(GeneralStorage::new(storage)?),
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
    extent: Cell<Location<CellStorage>>,
    allocation: AllocationId,
}

/// The sole disposition right for the original physical instance.
/// A prepaid return, when present, travels with this linear material.
#[must_use]
pub(crate) struct Disposition {
    reference: CellLocator,
    returning: Option<&'static CellReturn>,
}

impl CellLocator {
    fn new(
        slot: &'static CellStorage,
        generation: Generation,
        allocation: AllocationId,
        range: PhysicalRange,
    ) -> Self {
        Self {
            extent: Cell {
                position: Location {
                    storage: slot,
                    generation,
                },
                range,
            },
            allocation,
        }
    }

    pub(in crate::basis) fn slot(self) -> &'static CellStorage {
        self.extent.position.storage
    }

    pub(in crate::basis) fn id(self) -> CellId {
        self.extent.id()
    }

    fn allocation(self) -> AllocationId {
        self.allocation
    }

    pub(in crate::basis) fn physical(self) -> PhysicalRange {
        self.extent.range
    }

    fn state<'held>(self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        let state = &mut *held.state;
        if !ptr::eq(self.extent.position.storage, held.slot)
            || state.generation != Some(self.extent.position.generation)
            || !state.is_live()
        {
            return Err(Error::Scope);
        }
        Ok(state)
    }
}

impl Disposition {
    fn new(reference: CellLocator) -> Self {
        Self {
            reference,
            returning: None,
        }
    }

    pub(crate) fn slot(&self) -> &'static CellStorage {
        self.reference.slot()
    }

    pub(crate) fn id(&self) -> CellId {
        self.reference.id()
    }

    pub(crate) fn allocation(&self) -> AllocationId {
        self.reference.allocation()
    }

    pub(crate) fn physical(&self) -> PhysicalRange {
        self.reference.physical()
    }

    fn state<'held>(&self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        self.reference.state(held)
    }
}

mod authority;
pub(in crate::basis) use authority::DeriveSeal;
pub use authority::{CellPermit, Rights, derive_access};
pub(in crate::basis) use general::CareExit;
use general::GeneralPublication;
pub use general::care::{CareId, CareMode, CareObservation, CarePhase};
pub use general::{CellObject, CellPublicationId, CellReturn, PreparedCell, PrivateCell, direct};
pub(in crate::basis) use general::{InitializedCell, IssueSeal, care, conversion};

pub mod grip;
pub(crate) use grip::{Audience, Grip};

#[cfg(test)]
#[path = "../../../tests/basis/material/mod.rs"]
mod tests;
