//! Private Cell custody for the MMU's dedicated table-page material.
use super::{CellId, CellStorage, CellTurn, Disposition, Error, MappedRange, Plot, RetainedRange};
use crate::basis::pend;
use core::mem::MaybeUninit;
use {
    crate::utils::{
        allocator::treaty::Retired,
        sync::treaty::{TurnAccess, TurnLock, TurnPlan},
    },
    metal::memory::mmu::{
        table::{self, TableId},
        treaty::{TableMaterial as MmuTableMaterial, TableMaterialInfo},
    },
};

use {
    crate::utils::{
        allocator::treaty as allocator,
        sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
    },
    metal::memory::mmu::treaty::AcquireError,
};

// A dedicated table page retains its exclusive mapping across both
// operations. Neither exclusive ownership nor exposure implies admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Issued,
    Adopted,
}

impl From<TurnAcquireError> for AcquireError {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Empty => Self::Empty,
            TurnAcquireError::Capacity => Self::Capacity,
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Context => Self::Context,
        }
    }
}

pub(super) struct TableRecord {
    allocation: Plot,
    storage: TableMaterial,
    owner: TableId,
}

// One dedicated whole-page read/write access per Cell generation. Its
// position and first generation never vary. Only accepted bytes can be
// retained across a hardware publication.
enum TableMaterial {
    Exclusive(MappedRange<'static>, Option<Phase>),
    Retained(RetainedRange<'static>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialError {
    Refund(allocator::Error),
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

/// The unique accepted whole-page access and its original Cell move
/// together. No independent issuer can replace this dedicated access.
pub struct CellPage {
    cell: Disposition,
}

/// One private construction, tied to its original Table node and Cell.
/// Shutting the preparation keeps its material and any prepared access
/// available for abort, without creating a shared authorization holding.
pub struct PreparedPage {
    cell: Disposition,
    owner: TableId,
    closed: bool,
}

impl PreparedPage {
    fn check_open(&self) -> Result<(), MaterialError> {
        if self.closed {
            return Err(Error::Shut.into());
        }
        Ok(())
    }
}

pub struct PageTurn<'held>(CellTurn<'held>);

pub type TableError = table::TableError<MaterialError>;

fn info(cell: &Disposition) -> TableMaterialInfo<CellId, CellStorage, allocator::AllocationId> {
    TableMaterialInfo {
        slot: cell.slot(),
        identity: cell.id(),
        allocation: cell.allocation(),
        physical: cell.physical(),
    }
}

// Acceptance consumes the private preparation and updates the original
// access in the same Turn. Only that commit can create a CellPage.
unsafe impl MmuTableMaterial for CellPage {
    type Id = CellId;
    type Slot = CellStorage;
    type Error = MaterialError;
    type Prepared = PreparedPage;
    type Turn<'held> = PageTurn<'held>;
    type Allocation = allocator::AllocationId;
    type Retired = Retired;
    type Receipt = allocator::ReturnReceipt;
    type Mode = TurnMode;
    type Lock<T> = TurnLock<T>;
    type Access<'held> = TurnAccess<'held>;
    type Plan<'a, 'w>
        = TurnPlan<'a, 'w>
    where
        'a: 'w;
    type Workspace<'a, const N: usize> = TurnWorkspace<'a, N>;

    fn lock<T>(value: T) -> TurnLock<T> {
        TurnLock::new(value)
    }
    fn with_lock<T, R>(
        lock: &TurnLock<T>,
        apply: impl FnOnce(&mut T) -> R,
    ) -> Result<R, AcquireError> {
        lock.acquire(apply).map_err(Into::into)
    }
    fn workspace<'a, const N: usize>() -> TurnWorkspace<'a, N> {
        TurnWorkspace::new()
    }
    fn start_plan<'a: 'w, 'w, const N: usize>(
        space: &'w mut TurnWorkspace<'a, N>,
    ) -> TurnPlan<'a, 'w> {
        space.plan()
    }
    fn include<'a, T>(plan: &mut TurnPlan<'a, '_>, lock: &'a TurnLock<T>) -> Option<()> {
        plan.insert(lock).ok()
    }
    fn acquire<R>(
        plan: TurnPlan<'_, '_>,
        mode: TurnMode,
        apply: impl for<'held> FnOnce(&mut TurnAccess<'held>) -> R,
    ) -> Result<R, AcquireError> {
        plan.acquire(mode, apply).map_err(Into::into)
    }
    fn access<'a, T>(held: &'a mut TurnAccess<'_>, lock: &'a TurnLock<T>) -> Option<&'a mut T> {
        held.access(lock)
    }
    fn pair<'a, T>(
        held: &'a mut TurnAccess<'_>,
        first: &'a TurnLock<T>,
        second: &'a TurnLock<T>,
    ) -> Option<(&'a mut T, &'a mut T)> {
        held.access_pair(first, second)
    }
    unsafe fn begin_return(
        material: Retired,
        receipt: &mut Option<Self::Receipt>,
    ) -> Result<(), (Retired, Self::Error)> {
        unsafe { material.begin_return(receipt) }
            .map_err(|(original, error)| (original, MaterialError::Refund(error)))
    }
    fn finish_return(
        receipt: &Self::Receipt,
        mode: TurnMode,
    ) -> Result<(Self::Allocation, metal::model::PhysicalRange), Self::Error> {
        let returned = receipt.finish(mode).map_err(MaterialError::Refund)?;
        Ok((returned.allocation, returned.physical))
    }
    fn acknowledge(receipt: &Self::Receipt) -> Result<(), Self::Error> {
        receipt.acknowledge().map_err(MaterialError::Refund)
    }

    fn info(&self) -> TableMaterialInfo<CellId, CellStorage, allocator::AllocationId> {
        info(&self.cell)
    }

    fn prepared_info(
        prepared: &PreparedPage,
    ) -> TableMaterialInfo<CellId, CellStorage, allocator::AllocationId> {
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
        prepared.prepare_access(&mut held.0)?;
        Ok(())
    }

    fn accept(
        prepared: PreparedPage,
        held: &mut PageTurn<'_>,
    ) -> Result<Self, (PreparedPage, TableError)> {
        if let Err(error) = prepared.accept_access(&mut held.0) {
            return Err((prepared, error));
        }
        Ok(Self {
            cell: prepared.cell,
        })
    }

    fn shut(prepared: &mut PreparedPage) {
        prepared.closed = true;
    }

    fn bytes<'held>(
        &self,
        held: &'held mut PageTurn<'_>,
    ) -> Result<&'held mut [MaybeUninit<u8>], MaterialError> {
        Ok(self.private_bytes(&mut held.0)?)
    }

    fn freeze(&self, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        Ok(self.freeze_page(&mut held.0)?)
    }

    unsafe fn thaw(&self, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        Ok(unsafe { self.thaw_page(&mut held.0) }?)
    }

    unsafe fn live(
        &self,
        held: &mut PageTurn<'_>,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, MaterialError> {
        Ok(self.retained_table(&mut held.0)?)
    }

    unsafe fn retire(
        &self,
        held: &mut PageTurn<'_>,
        node: TableId,
    ) -> Result<Retired, MaterialError> {
        Ok(self.cell.retire_private(&mut held.0, node, true)?)
    }

    fn abort(
        prepared: &PreparedPage,
        held: &mut PageTurn<'_>,
        node: TableId,
    ) -> Result<Retired, MaterialError> {
        if prepared.owner != node {
            return Err(Error::Scope.into());
        }
        Ok(prepared.cell.retire_private(&mut held.0, node, false)?)
    }
}

mod construction;
pub use construction::publish;
mod usage;

#[cfg(test)]
#[path = "../../../../tests/metal/memory/mmu/material.rs"]
mod tests;
