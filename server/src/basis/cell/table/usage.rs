//! One Table node owns the only whole-page access in this Cell generation.
use super::{CellPage, MaterialError, PreparedPage, TableError, TableMaterial, TableRecord};
use crate::basis::cell::{Cell, CellTurn, Error, UsePhase};
use crate::utils::allocator::treaty::Retired;
use core::mem::MaybeUninit;
use metal::memory::mmu::table::TableId;

impl PreparedPage {
    fn original<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
    ) -> Result<&'held mut Option<UsePhase>, Error> {
        let record = self
            .cell
            .state(held)?
            .table_mut()?
            .as_mut()
            .ok_or(Error::Scope)?;
        if record.owner != self.owner {
            return Err(Error::Scope);
        }
        match &mut record.storage {
            TableMaterial::Exclusive(_, access) => Ok(access),
            TableMaterial::Retained(_) => Err(Error::Access),
        }
    }

    pub(super) fn prepare_access(&self, held: &mut CellTurn<'_>) -> Result<(), Error> {
        let access = self.original(held)?;
        match access {
            None => *access = Some(UsePhase::Issued),
            Some(UsePhase::Issued) => (),
            Some(UsePhase::Adopted) => return Err(Error::Access),
        }
        Ok(())
    }

    pub(super) fn accept_access(&self, held: &mut CellTurn<'_>) -> Result<(), TableError> {
        self.check_open().map_err(TableError::Material)?;
        let access = self
            .original(held)
            .map_err(MaterialError::Cell)
            .map_err(TableError::Material)?;
        if *access != Some(UsePhase::Issued) {
            return Err(TableError::State);
        }
        *access = Some(UsePhase::Adopted);
        Ok(())
    }
}

impl CellPage {
    pub(super) fn private_bytes<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
    ) -> Result<&'held mut [MaybeUninit<u8>], Error> {
        let record = self
            .cell
            .state(held)?
            .table_mut()?
            .as_mut()
            .ok_or(Error::Scope)?;
        let TableMaterial::Exclusive(mapping, Some(UsePhase::Adopted)) = &mut record.storage else {
            return Err(Error::Access);
        };
        Ok(mapping.bytes())
    }

    /// The caller keeps both owners protected during the native access.
    pub(super) fn retained_table(
        &self,
        held: &mut CellTurn<'_>,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, Error> {
        let record = self
            .cell
            .state(held)?
            .table_mut()?
            .as_ref()
            .ok_or(Error::Scope)?;
        let TableMaterial::Retained(storage) = &record.storage else {
            return Err(Error::Access);
        };
        Ok(storage.bytes())
    }

    pub(super) fn freeze_page(&self, held: &mut CellTurn<'_>) -> Result<(), Error> {
        let slot = self.cell.state(held)?.table_mut()?;
        let record = slot.as_ref().expect("live table Cell");
        if !matches!(
            record.storage,
            TableMaterial::Exclusive(_, Some(UsePhase::Adopted))
        ) {
            return Err(Error::Access);
        }
        let record = slot.take().expect("checked Cell access");
        let TableMaterial::Exclusive(mapping, _) = record.storage else {
            unreachable!("checked exclusive mapping");
        };
        *slot = Some(TableRecord {
            storage: TableMaterial::Retained(mapping.into_retained()),
            ..record
        });
        Ok(())
    }

    /// # Safety
    /// The original owner has excluded all hardware and conflicting access to
    /// this page and kept its original working mapping live.
    pub(super) unsafe fn thaw_page(&self, held: &mut CellTurn<'_>) -> Result<(), Error> {
        let slot = self.cell.state(held)?.table_mut()?;
        let record = slot.as_ref().expect("live table Cell");
        if !matches!(record.storage, TableMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let record = slot.take().expect("checked Cell access");
        let TableMaterial::Retained(mapping) = record.storage else {
            unreachable!("checked retained mapping");
        };
        *slot = Some(TableRecord {
            storage: TableMaterial::Exclusive(
                unsafe { mapping.into_exclusive() },
                Some(UsePhase::Adopted),
            ),
            ..record
        });
        Ok(())
    }
}

impl Cell {
    /// Abort a private construction or retire an accepted page. The Table
    /// owner has excluded hardware and holds the original TableStore Turn.
    pub(super) fn retire_private(
        &self,
        held: &mut CellTurn<'_>,
        owner: TableId,
        adopted: bool,
    ) -> Result<Retired, Error> {
        let slot = self.state(held)?.table_mut()?;
        let record = slot.as_ref().expect("live table Cell");
        if record.owner != owner {
            return Err(Error::Scope);
        }
        let TableMaterial::Exclusive(_, phase) = &record.storage else {
            return Err(Error::Access);
        };
        if (*phase == Some(UsePhase::Adopted)) != adopted {
            return Err(Error::Scope);
        }
        let TableRecord { allocation, .. } = slot.take().expect("validated Cell");
        // Hardware reachability and the last mapped borrow have ended.
        Ok(unsafe { allocation.retire() })
    }
}
