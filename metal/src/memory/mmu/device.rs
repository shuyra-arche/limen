//! Native descriptor format for admitted 4 KiB device tables.

use super::{TableFormat, TableLayout, binding::BindingControl, descriptor};
use core::{mem::MaybeUninit, ptr::NonNull};

/// Original 4 KiB little-endian I/O table format and its device visibility.
///
/// # Safety
/// Return one to three real levels, and accept only complete 4 KiB input pages
/// and encodable physical tables/frames.
/// Encode the exact child level and requested rights. Each supported level has
/// at most 512 reachable little-endian 64-bit words. Zero is invalid. Admitted descriptors stay
/// unchanged during hardware use. Publish the initial zeros and every edited
/// word to the native walker before returning.
pub unsafe trait Format: Copy + Eq + 'static {
    fn levels(self) -> usize;
    /// A shallow top-level input range can reach only a prefix of its page.
    fn entries(self, _level: usize) -> usize {
        descriptor::TABLE_ENTRIES
    }
    fn accepts_iova(self, address: u64) -> bool;
    fn table_page(self, address: u64) -> bool;
    fn branch_word(self, level: usize, child: u64) -> Option<u64>;
    fn leaf_word(self, frame: u64, access: LeafAccess) -> Option<u64>;
    /// # Safety
    /// The entire byte extent is mapped, initialized, and pinned. The caller
    /// holds its original table authority and excludes conflicting writers.
    /// Order all CPU stores and make them visible to this format's walker.
    unsafe fn publish(self, bytes: *const u8, length: usize);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeafAccess {
    Read,
    Write,
    ReadWrite,
}

/// A controller that binds a root of its own native device table format.
///
/// # Safety
/// Context preparation and binding must preserve the supplied root, format,
/// requester and tag. Admit only combinations that match the controller's
/// actual routing and translation capabilities.
pub unsafe trait TreeBinding: BindingControl {
    type Format: Format;

    fn tree_context(
        &self,
        format: Self::Format,
        root: u64,
        requester: u32,
        tag: u32,
    ) -> Result<Self::Context, Self::Error>;

    fn busy() -> Self::Error;
    fn stale() -> Self::Error;
}

unsafe impl<F: Format> TableFormat for F {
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
            bytes: descriptor::PAGE_BYTES,
            alignment: descriptor::PAGE_BYTES as usize,
            entries,
        })
    }

    fn addresses_table(self, level: usize, address: u64) -> bool {
        self.layout(level).is_some() && self.table_page(address)
    }

    fn claims(self, _level: usize) {}
    fn claimed(self, _: &(), _index: usize) -> bool {
        false
    }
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

    fn branch(self, level: usize, address: u64) -> Option<u64> {
        match level {
            1 | 2 if level < self.levels() => self.branch_word(level, address),
            _ => None,
        }
    }

    fn matches_branch(self, level: usize, address: u64, entry: u64) -> bool {
        self.branch(level, address) == Some(entry)
    }
}
