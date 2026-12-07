//! Use and retire the unique access belonging to the original Table slot.
use super::{TableMaterial, TableOwner, TableRecord, TableSlot};
use crate::basis::cell::{
    Cell, CellTurn, Error, Rights, Use, UseId, UsePhase, UseRecord, full_range,
};
use crate::metal::{
    identity::treaty::{Generation, Key, Slot},
    memory::allocator::treaty::Retired,
};
use core::mem::MaybeUninit;

impl TableSlot {
    fn accepted(&self, access: &Use) -> Result<&UseRecord<UsePhase>, Error> {
        let record = self.access.as_ref().ok_or(Error::Access)?;
        record.check(access)?;
        if record.state != UsePhase::Adopted {
            return Err(Error::Access);
        }
        Ok(record)
    }
}

impl Cell {
    fn table_access<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
        owner: TableOwner,
    ) -> Result<&'held mut Option<UseRecord<UsePhase>>, Error> {
        let slot = self.state(held)?.table_mut()?;
        let record = slot.record.as_ref().ok_or(Error::Scope)?;
        if record.owner != owner {
            return Err(Error::Scope);
        }
        Ok(&mut slot.access)
    }

    pub(super) fn prepare_table(
        &self,
        held: &mut CellTurn<'_>,
        owner: TableOwner,
    ) -> Result<Use, Error> {
        let record = self.table_access(held, owner)?;
        if record.is_some() {
            return Err(Error::Access);
        }
        // The dedicated table slot is never recycled within this Cell.
        let id = UseId(Key::new(
            self.id(),
            Slot::new(0).expect("dedicated access slot"),
            Generation::FIRST,
        ));
        let (entry, access) = UseRecord::prepare(
            id,
            full_range(self.physical()),
            Rights::READ_WRITE,
            UsePhase::Issued,
        );
        *record = Some(entry);
        Ok(access)
    }

    pub(super) fn accept_table(
        &self,
        held: &mut CellTurn<'_>,
        owner: TableOwner,
        access: &Use,
    ) -> Result<(), Error> {
        let record = self.table_access(held, owner)?;
        let record = record.as_mut().ok_or(Error::Access)?;
        record.check(access)?;
        if record.state != UsePhase::Issued {
            return Err(Error::Access);
        }
        if record.range != full_range(self.physical()) || record.rights != Rights::READ_WRITE {
            return Err(Error::Scope);
        }
        record.state = UsePhase::Adopted;
        Ok(())
    }

    pub(crate) fn bytes<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
        access: &Use,
    ) -> Result<&'held mut [MaybeUninit<u8>], Error> {
        let slot = self.state(held)?.table_mut()?;
        let range = slot.accepted(access)?.range;
        let record = slot.record.as_mut().expect("live table Cell");
        let TableMaterial::Exclusive(mapping) = &mut record.storage else {
            return Err(Error::Access);
        };
        let start = usize::try_from(range.start().get()).map_err(|_| Error::Scope)?;
        let end = usize::try_from(range.end().get()).map_err(|_| Error::Scope)?;
        mapping.bytes().get_mut(start..end).ok_or(Error::Scope)
    }

    /// Locate the bytes of this exact accepted, retained table use. The
    /// caller keeps both owners protected during any native access.
    pub(crate) fn retained_table(
        &self,
        held: &mut CellTurn<'_>,
        access: &Use,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, Error> {
        let slot = self.state(held)?.table_mut()?;
        let registered = slot.accepted(access)?;
        if registered.range != full_range(self.physical())
            || registered.rights != Rights::READ_WRITE
        {
            return Err(Error::Scope);
        }
        let record = slot.record.as_ref().expect("live table Cell");
        let TableMaterial::Retained(storage) = &record.storage else {
            return Err(Error::Access);
        };
        Ok(storage.bytes())
    }

    /// Retain the exact storage while ending its exclusive byte reference.
    pub(crate) fn freeze(&self, held: &mut CellTurn<'_>, access: &Use) -> Result<(), Error> {
        let slot = self.state(held)?.table_mut()?;
        slot.accepted(access)?;
        let record = slot.record.as_ref().expect("live table Cell");
        if !matches!(record.storage, TableMaterial::Exclusive(_)) {
            return Err(Error::Access);
        }
        let record = slot.record.take().expect("checked Cell access");
        let TableMaterial::Exclusive(mapping) = record.storage else {
            unreachable!("checked exclusive mapping");
        };
        slot.record = Some(TableRecord {
            storage: TableMaterial::Retained(mapping.into_retained()),
            ..record
        });
        Ok(())
    }

    /// # Safety
    /// The original owner has excluded all hardware and conflicting access to
    /// this page and kept its original working mapping live.
    pub(crate) unsafe fn thaw(&self, held: &mut CellTurn<'_>, access: &Use) -> Result<(), Error> {
        let slot = self.state(held)?.table_mut()?;
        slot.accepted(access)?;
        let record = slot.record.as_ref().expect("live table Cell");
        if !matches!(record.storage, TableMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let record = slot.record.take().expect("checked Cell access");
        let TableMaterial::Retained(mapping) = record.storage else {
            unreachable!("checked retained mapping");
        };
        slot.record = Some(TableRecord {
            storage: TableMaterial::Exclusive(unsafe { mapping.into_exclusive() }),
            ..record
        });
        Ok(())
    }

    /// Withdraw the original table's only private use and end its mapped borrow.
    ///
    /// The actual table owner has excluded publication to hardware and retains
    /// the TableStore Turn. Prepared and accepted private uses both end here.
    pub(in crate::basis) fn retire_private(
        &self,
        held: &mut CellTurn<'_>,
        owner: TableOwner,
        access: Option<&Use>,
    ) -> Result<Retired, Error> {
        let slot = self.state(held)?.table_mut()?;
        let record = slot.record.as_ref().expect("live table Cell");
        let registered = &slot.access;
        if record.owner != owner || registered.is_some() != access.is_some() {
            return Err(Error::Scope);
        }
        if let Some(access) = access {
            registered.as_ref().expect("registered use").check(access)?;
        }
        if !matches!(record.storage, TableMaterial::Exclusive(_)) {
            return Err(Error::Access);
        }
        let TableRecord {
            allocation,
            storage,
            ..
        } = slot.record.take().expect("validated Cell");
        let TableMaterial::Exclusive(_ended) = storage else {
            unreachable!("checked exclusive mapping");
        };
        // Hardware reachability has ended and the former mapping is no longer used.
        slot.access = None;
        Ok(unsafe { allocation.retire() })
    }
}
