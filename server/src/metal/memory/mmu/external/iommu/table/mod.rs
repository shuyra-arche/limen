//! First-stage Sv39 tables with one owner for each physical page.
use super::translation::{Access, Sv39};
use crate::metal::{
    memory::mmu::{
        descriptor,
        table::{TableError, TableId, TableStore},
        treaty::{TableFormat, TableLayout, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use core::mem::MaybeUninit;
#[cfg(limen_cooperative)]
use core::ptr::NonNull;
use limen_treaty::model::{ByteLength, PhysicalAddress};

/// An IOMMU first-stage table has 512 little-endian 64-bit descriptors
/// at each of its three levels. The format supports private construction and exact, quiescent leaf edits.
unsafe impl TableFormat for Sv39 {
    type Entry = u64;
    type PrivateEntry = descriptor::Descriptor;
    type RootBorrow = ();
    type Claims = ();

    fn layout(self, level: usize) -> Option<TableLayout> {
        (level < 3).then_some(TableLayout {
            bytes: ByteLength::new(descriptor::PAGE_BYTES),
            alignment: descriptor::PAGE_BYTES as usize,
            entries: descriptor::TABLE_ENTRIES,
        })
    }

    fn addresses_table(self, level: usize, address: PhysicalAddress) -> bool {
        self.layout(level).is_some() && self.branch_entry(address).is_ok()
    }

    fn claims(self, _level: usize) {}
    #[cfg(limen_cooperative)]
    fn claimed(self, _: &(), _index: usize) -> bool {
        false
    }
    #[cfg(limen_cooperative)]
    fn borrowed(self, _: (), _index: usize) -> bool {
        false
    }

    fn initialize(self, level: usize, bytes: &mut [MaybeUninit<u8>]) -> bool {
        if self.layout(level).is_none() || descriptor::entries(bytes).is_none() {
            return false;
        }
        bytes.fill(MaybeUninit::new(0));
        true
    }

    fn private_entry(
        self,
        level: usize,
        bytes: &mut [MaybeUninit<u8>],
        index: usize,
    ) -> Option<&mut Self::PrivateEntry> {
        self.layout(level)?;
        descriptor::entries(bytes)?.get_mut(index)
    }

    unsafe fn read_private(entry: &Self::PrivateEntry) -> u64 {
        unsafe { descriptor::decode(entry) }
    }

    fn write_private(entry: &mut Self::PrivateEntry, value: u64) {
        descriptor::encode(entry, value);
    }

    #[cfg(limen_cooperative)]
    unsafe fn read_live(
        self,
        level: usize,
        bytes: NonNull<[MaybeUninit<u8>]>,
        index: usize,
    ) -> Option<u64> {
        self.layout(level)?;
        let entry = descriptor::LiveEntry::locate(bytes, index)?;
        Some(unsafe { entry.read() })
    }

    fn empty(self, _level: usize) -> u64 {
        0
    }

    fn branch(self, level: usize, address: PhysicalAddress) -> Option<u64> {
        match level {
            1 | 2 => self.branch_entry(address).ok(),
            _ => None,
        }
    }

    fn matches_branch(self, level: usize, address: PhysicalAddress, entry: u64) -> bool {
        self.branch(level, address) == Some(entry)
    }
}

/// Place a non-executable, unprivileged device leaf in a private 4 KiB table.
///
/// # Safety
/// Retain the original frame, its access and its DMA visibility for every
/// device use until the original requests and native translations retire.
pub unsafe fn map_leaf<M: TableMaterial>(
    table: &TableStore<M, Sv39>,
    id: TableId,
    index: usize,
    physical: PhysicalAddress,
    access: Access,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    if table.level != 0 {
        return Err(TableError::Layout);
    }
    let leaf = table
        .format
        .leaf_entry(physical, access)
        .map_err(|_| TableError::Layout)?;
    table.with_node(id, mode, |node, held| {
        let entry = node
            .private()?
            .entry(held, table.format, table.level, index)?;
        if unsafe { descriptor::decode(entry) } != 0 {
            return Err(TableError::Occupied);
        }
        descriptor::encode(entry, leaf);
        Ok(())
    })
}

#[cfg(limen_cooperative)]
mod root;
#[cfg(limen_cooperative)]
pub use root::{FrozenTree, TreeRetirement};

#[cfg(limen_cooperative)]
mod binding;
#[cfg(limen_cooperative)]
pub use binding::{TreeUse, TreeUsePhase};

#[cfg(limen_cooperative)]
mod edit;
#[cfg(limen_cooperative)]
pub use edit::{DeviceLeaf, IdleEdit};
