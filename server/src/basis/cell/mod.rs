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

pub mod table;
#[cfg(any(limen_cooperative, test))]
use crate::metal::identity::treaty::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellId {
    slot: usize,
    generation: Generation,
}

/// A byte interval in an exact Cell generation. This value identifies a
/// target; physical access still requires a live grant and an accepted use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellRegion {
    pub cell: CellId,
    pub bytes: ByteRange,
}

struct State {
    generation: Option<Generation>,
    cell: Option<Record>,
    accesses: AccessStore,
}

struct Record {
    allocation: Allocation,
    storage: Storage,
    role: Role,
    admission: Admission,
    #[cfg(any(limen_cooperative, test))]
    last_maintenance: Option<Generation>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Admission {
    Open,
    #[cfg(any(limen_cooperative, test))]
    Maintaining(maintenance::Maintenance),
    Shut,
}

/// Original custodian of a dedicated table page, scoped to one supply generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) struct TableOwner {
    pub(in crate::basis) scope: usize,
    pub(in crate::basis) generation: Generation,
}

/// The dedicated first-use policy is not a different physical source.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Ordinary,
    Table(TableOwner),
}

/// Only a category checked against this slot's fixed access store may be published.
#[derive(Clone, Copy)]
struct Publication {
    id: CellId,
    role: Role,
}

enum Storage {
    Exclusive(MappedRange<'static>),
    Retained(RetainedRange<'static>),
    #[cfg(any(limen_cooperative, test))]
    WithMaintenanceReceiver,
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
            cell: None,
            accesses: AccessStore::Table(None),
        }))
    }

    pub fn for_ordinary<const CAPACITY: usize>(
        storage: &'static mut AccessStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        Ok(Self(TurnLock::new(State {
            generation: None,
            cell: None,
            accesses: AccessStore::Ordinary(OrdinaryAccesses::new(storage)?),
        })))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("Cell storage");
    }

    #[cfg(limen_cooperative)]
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

    pub(in crate::basis) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        owner: TableOwner,
        material: &mut Option<MappedStorage<'static>>,
    ) -> Result<(Cell, CellPermit), Error> {
        let role = Role::Table(owner);
        let publication = self.preflight_publication(held, role)?;
        Ok(self.publish_preflighted(
            held,
            publication,
            Admission::Open,
            material.take().expect("original issued material"),
            Rights::READ_WRITE,
        ))
    }

    fn preflight_publication(
        &'static self,
        held: &mut TurnAccess<'_>,
        role: Role,
    ) -> Result<Publication, Error> {
        let scope = core::ptr::from_ref(self).addr();
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.cell.is_some() {
            return Err(Error::Occupied);
        }
        if !matches!(
            (&state.accesses, role),
            (AccessStore::Table(_), Role::Table(_)) | (AccessStore::Ordinary(_), Role::Ordinary)
        ) || !state.accesses.is_empty()
        {
            return Err(Error::Scope);
        }
        let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
        Ok(Publication {
            role,
            id: CellId {
                slot: scope,
                generation,
            },
        })
    }

    fn publish_preflighted(
        &'static self,
        held: &mut TurnAccess<'_>,
        publication: Publication,
        admission: Admission,
        material: MappedStorage<'static>,
        rights: Rights,
    ) -> (Cell, CellPermit) {
        let Publication { id, role } = publication;
        assert_eq!(id.slot, ptr::from_ref(self).addr());
        let state = held.access(&self.0).expect("preflighted Cell storage");
        assert!(state.cell.is_none() && state.accesses.is_empty());
        assert_eq!(Generation::next(state.generation), Some(id.generation));
        let allocation = material.id();
        let physical = material.physical();
        let (issued, mapping) = material.into_parts();
        state.cell = Some(Record {
            allocation: issued,
            storage: match role {
                Role::Ordinary => Storage::Retained(mapping.into_retained()),
                Role::Table(_) => Storage::Exclusive(mapping),
            },
            role,
            admission,
            #[cfg(any(limen_cooperative, test))]
            last_maintenance: matches!(admission, Admission::Maintaining(_))
                .then_some(Generation::FIRST),
        });
        state.generation = Some(id.generation);
        (
            Cell(CellRef {
                slot: self,
                id,
                allocation,
                physical,
            }),
            CellPermit {
                cell: id,
                role,
                range: full_range(physical),
                rights,
            },
        )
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
    Acquire(TurnAcquireError),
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
#[must_use]
pub(crate) struct Cell(CellRef);

/// The first Read/Write ceiling covers this exact instance and range.
/// Its role restricts dedicated table access to the original table node.
#[derive(Clone, Copy)]
pub(crate) struct CellPermit {
    cell: CellId,
    role: Role,
    range: ByteRange,
    rights: Rights,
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

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn physical(self) -> PhysicalRange {
        self.physical
    }

    fn state<'held>(self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        let state = &mut *held.state;
        if !ptr::eq(self.slot, held.slot)
            || state.generation != Some(self.id.generation)
            || state.cell.is_none()
        {
            return Err(Error::Scope);
        }
        Ok(state)
    }
}

impl Cell {
    pub(crate) fn slot(&self) -> &'static CellSlot {
        self.0.slot
    }

    pub(crate) fn id(&self) -> CellId {
        self.0.id
    }

    pub(crate) fn allocation(&self) -> AllocationId {
        self.0.allocation
    }

    pub(crate) fn physical(&self) -> PhysicalRange {
        self.0.physical
    }

    fn state<'held>(&self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        self.0.state(held)
    }
}

pub(super) mod construction;
#[cfg(any(limen_cooperative, test))]
pub(super) mod conversion;
mod disposition;
#[cfg(any(limen_cooperative, test))]
pub(super) mod maintenance;
#[cfg(limen_cooperative)]
pub use access::PhysicalGrant;
pub use access::{AccessCursor, AccessDiscovery};
#[cfg(any(limen_cooperative, test))]
pub use disposition::CellReturn;
#[cfg(any(limen_cooperative, test))]
pub(in crate::basis) use maintenance::{ControlRef, MaintenanceExit};
#[cfg(any(limen_cooperative, test))]
pub use maintenance::{MaintenanceId, MaintenanceMode, MaintenancePhase};

mod access;
#[cfg(any(limen_cooperative, test))]
pub use access::AccessConsumer;
#[cfg(limen_cooperative)]
pub(in crate::basis) use access::Audience;
use access::Preparation;
pub use access::{AccessId, AccessPreparation, AccessRequest, AccessStorage, Rights};
use access::{AccessPhase, AccessRecord, AccessState, AccessStore, OrdinaryAccesses};
mod origin;
pub use origin::CellOrigin;
use origin::Construction;
#[cfg(limen_cooperative)]
pub mod direct;
#[cfg(limen_cooperative)]
pub mod fixed_dma;
#[cfg(limen_cooperative)]
pub(crate) use access::{AcceptedAccess, PreparedAccess};

#[cfg(test)]
#[path = "../../../tests/basis/cell.rs"]
mod tests;
