//! Device page tables with their original physical material and native binding.

use crate::metal::{
    memory::mmu::{
        descriptor,
        table::{TableError, TableId, TableStore},
        treaty::{BindingControl, TableFormat, TableLayout, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use core::mem::MaybeUninit;
#[cfg(limen_cooperative)]
use core::ptr::NonNull;
use limen_treaty::model::{ByteLength, ExternalAddress, PhysicalAddress};

/// Original 4 KiB little-endian I/O table format and its device visibility.
///
/// # Safety
/// Return one to three real levels, and accept only complete 4 KiB input pages
/// and encodable physical tables/frames.
/// Encode the exact child level and requested rights. Each supported level has
/// at most 512 reachable little-endian 64-bit words. Zero is invalid. Admitted descriptors stay
/// unchanged during hardware use. Publish the initial zeros and every edited
/// word to the native walker before returning.
pub unsafe trait DeviceFormat: Copy + Eq + 'static {
    fn levels(self) -> usize;
    /// A shallow top-level input range can reach only a prefix of its page.
    fn entries(self, _level: usize) -> usize {
        descriptor::TABLE_ENTRIES
    }
    fn accepts_iova(self, address: ExternalAddress) -> bool;
    fn table_page(self, address: PhysicalAddress) -> bool;
    fn branch_word(self, level: usize, child: PhysicalAddress) -> Option<u64>;
    fn leaf_word(self, frame: PhysicalAddress, access: DeviceAccess) -> Option<u64>;
    /// # Safety
    /// The entire byte extent is mapped, initialized, and pinned. The caller
    /// holds its original table authority and excludes conflicting writers.
    /// Order all CPU stores and make them visible to this format's walker.
    unsafe fn publish(self, bytes: *const u8, length: usize);
}

/// Match the admitted table hardware and build its real directory context.
pub trait DeviceBinding: BindingControl {
    type Format: DeviceFormat;
    fn tree_context(
        &self,
        format: Self::Format,
        root: PhysicalAddress,
        requester: u32,
        tag: u32,
    ) -> Result<Self::Context, Self::Error>;
    fn busy() -> Self::Error;
    fn stale() -> Self::Error;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceAccess {
    Read,
    Write,
    ReadWrite,
}

unsafe impl<F: DeviceFormat> TableFormat for F {
    type Entry = u64;
    type PrivateEntry = descriptor::Descriptor;
    type RootBorrow = ();
    type Claims = ();

    fn layout(self, level: usize) -> Option<TableLayout> {
        let entries = self.entries(level);
        ((1..=3).contains(&self.levels())
            && level < self.levels()
            && (1..=descriptor::TABLE_ENTRIES).contains(&entries))
        .then_some(TableLayout {
            bytes: ByteLength::new(descriptor::PAGE_BYTES),
            alignment: descriptor::PAGE_BYTES as usize,
            entries,
        })
    }

    fn addresses_table(self, level: usize, address: PhysicalAddress) -> bool {
        self.layout(level).is_some() && self.table_page(address)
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
        unsafe { self.publish(bytes.as_ptr().cast(), bytes.len()) };
        true
    }

    fn private_entry(
        self,
        level: usize,
        bytes: &mut [MaybeUninit<u8>],
        index: usize,
    ) -> Option<&mut Self::PrivateEntry> {
        if index >= self.layout(level)?.entries {
            return None;
        }
        descriptor::entries(bytes)?.get_mut(index)
    }

    unsafe fn read_private(entry: &Self::PrivateEntry) -> u64 {
        unsafe { descriptor::decode(entry) }
    }

    fn write_private(entry: &mut Self::PrivateEntry, value: u64) {
        descriptor::encode(entry, value);
    }

    fn publish_private(self, entry: &mut Self::PrivateEntry, value: u64) {
        Self::write_private(entry, value);
        unsafe { self.publish(entry.as_ptr().cast(), entry.len()) };
    }

    #[cfg(limen_cooperative)]
    unsafe fn read_live(
        self,
        level: usize,
        bytes: NonNull<[MaybeUninit<u8>]>,
        index: usize,
    ) -> Option<u64> {
        if index >= self.layout(level)?.entries {
            return None;
        }
        let entry = descriptor::LiveEntry::locate(bytes, index)?;
        Some(unsafe { entry.read() })
    }

    fn empty(self, _level: usize) -> u64 {
        0
    }

    fn branch(self, level: usize, address: PhysicalAddress) -> Option<u64> {
        match level {
            1 | 2 if level < self.levels() => self.branch_word(level, address),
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
pub unsafe fn map_leaf<M: TableMaterial, F: DeviceFormat>(
    table: &TableStore<M, F>,
    id: TableId,
    index: usize,
    physical: PhysicalAddress,
    access: impl Into<DeviceAccess>,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    if table.level != 0 {
        return Err(TableError::Layout);
    }
    let leaf = table
        .format
        .leaf_word(physical, access.into())
        .ok_or(TableError::Layout)?;
    table.with_node(id, mode, |node, held| {
        let entry = node
            .private()?
            .entry(held, table.format, table.level, index)?;
        if unsafe { descriptor::decode(entry) } != 0 {
            return Err(TableError::Occupied);
        }
        table.format.publish_private(entry, leaf);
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
