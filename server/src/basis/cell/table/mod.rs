//! Private Cell custody for the MMU's dedicated table-page material.
use super::{
    Cell, CellId, CellStorage, CellTurn, Error, MappedRange, Plot, RetainedRange, Use, UsePhase,
    UseRecord,
};
use crate::basis::pend;
use crate::metal::{
    identity::treaty::Generation,
    memory::{
        allocator::treaty::Retired,
        mmu::{
            table::{self, TableId},
            treaty::{TableMaterial as MmuTableMaterial, TableMaterialInfo},
        },
    },
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};
use core::mem::MaybeUninit;

pub(super) struct TableSlot {
    pub(super) record: Option<TableRecord>,
    pub(super) access: Option<UseRecord<UsePhase>>,
}

pub(super) struct TableRecord {
    pub(super) allocation: Plot,
    pub(super) storage: TableMaterial,
    pub(super) owner: TableOwner,
}

/// Original custodian of a dedicated table page, scoped to one supply generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) struct TableOwner {
    pub(in crate::basis) scope: usize,
    pub(in crate::basis) generation: Generation,
}

pub(super) enum TableMaterial {
    Exclusive(MappedRange<'static>),
    Retained(RetainedRange<'static>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialError {
    Cell(Error),
    Pend(pend::Error),
}

impl From<Error> for MaterialError {
    fn from(error: Error) -> Self {
        Self::Cell(error)
    }
}

impl From<pend::Error> for MaterialError {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

/// Cell material held by the actual Metal Table node.
pub struct CellPage {
    cell: Cell,
    access: Use,
}

/// One private construction, tied to its original Table node and Cell.
/// Shutting the preparation keeps its material and any prepared access
/// available for abort, without creating a shared authorization holding.
pub struct PreparedPage {
    cell: Cell,
    owner: TableOwner,
    admission: Admission,
    access: Option<Use>,
}

enum Admission {
    Open,
    Shut,
}

impl PreparedPage {
    fn check_open(&self) -> Result<(), MaterialError> {
        match self.admission {
            Admission::Open => Ok(()),
            Admission::Shut => Err(Error::Shut.into()),
        }
    }
}

pub struct PageTurn<'held>(CellTurn<'held>);

pub type TableError = table::TableError<MaterialError>;

fn owner(node: TableId) -> TableOwner {
    TableOwner {
        scope: node.scope(),
        generation: node.generation(),
    }
}

fn info(cell: &Cell) -> TableMaterialInfo<CellId, CellStorage> {
    TableMaterialInfo {
        slot: cell.slot(),
        identity: cell.id(),
        allocation: cell.allocation(),
        physical: cell.physical(),
    }
}

// Acceptance consumes the unique private preparation in the same Turn as
// its dedicated access. The stored Cell and access remain the linear pair.
unsafe impl MmuTableMaterial for CellPage {
    type Id = CellId;
    type Slot = CellStorage;
    type Error = MaterialError;
    type Prepared = PreparedPage;
    type Turn<'held> = PageTurn<'held>;

    fn info(&self) -> TableMaterialInfo<CellId, CellStorage> {
        info(&self.cell)
    }

    fn prepared_info(prepared: &PreparedPage) -> TableMaterialInfo<CellId, CellStorage> {
        info(&prepared.cell)
    }

    fn plan<'a>(slot: &'a CellStorage, plan: &mut TurnPlan<'a, '_>) {
        slot.plan(plan);
    }

    fn together<'held, Owner>(
        slot: &'held CellStorage,
        held: &'held mut TurnAccess<'_>,
        owner: &'held TurnLock<Owner>,
    ) -> (&'held mut Owner, PageTurn<'held>) {
        let (owner, cell) = slot.together(held, owner);
        (owner, PageTurn(cell))
    }

    fn prepare(prepared: &mut PreparedPage, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        prepared.check_open()?;
        if prepared.access.is_none() {
            prepared.access = Some(prepared.cell.prepare_table(&mut held.0, prepared.owner)?);
        }
        Ok(())
    }

    fn accept(
        prepared: PreparedPage,
        held: &mut PageTurn<'_>,
    ) -> Result<Self, (PreparedPage, TableError)> {
        let checked = (|| {
            prepared.check_open().map_err(TableError::Material)?;
            let access = prepared.access.as_ref().ok_or(TableError::State)?;
            prepared
                .cell
                .accept_table(&mut held.0, prepared.owner, access)
                .map_err(MaterialError::from)
                .map_err(TableError::Material)?;
            Ok(())
        })();
        if let Err(error) = checked {
            return Err((prepared, error));
        }
        Ok(Self {
            cell: prepared.cell,
            access: prepared.access.expect("accepted original access"),
        })
    }

    fn shut(prepared: &mut PreparedPage) {
        prepared.admission = Admission::Shut;
    }

    fn bytes<'held>(
        &self,
        held: &'held mut PageTurn<'_>,
    ) -> Result<&'held mut [MaybeUninit<u8>], MaterialError> {
        Ok(self.cell.bytes(&mut held.0, &self.access)?)
    }

    fn freeze(&self, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        Ok(self.cell.freeze(&mut held.0, &self.access)?)
    }

    unsafe fn thaw(&self, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        Ok(unsafe { self.cell.thaw(&mut held.0, &self.access) }?)
    }

    unsafe fn live(
        &self,
        held: &mut PageTurn<'_>,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, MaterialError> {
        Ok(self.cell.retained_table(&mut held.0, &self.access)?)
    }

    unsafe fn retire(
        &self,
        held: &mut PageTurn<'_>,
        node: TableId,
    ) -> Result<Retired, MaterialError> {
        Ok(self
            .cell
            .retire_private(&mut held.0, owner(node), Some(&self.access))?)
    }

    fn abort(
        prepared: &PreparedPage,
        held: &mut PageTurn<'_>,
        node: TableId,
    ) -> Result<Retired, MaterialError> {
        Ok(prepared
            .cell
            .retire_private(&mut held.0, owner(node), prepared.access.as_ref())?)
    }
}

mod construction;
pub use construction::publish;
mod usage;
