//! Native geometry and descriptor rules for owned CPU tables.

use crate::model::InternalAddress;
use crate::model::PhysicalAddress;
use core::mem::MaybeUninit;
use core::ptr::NonNull;

use super::{
    InternalFormat,
    descriptor::{self, PAGE_BYTES, TABLE_ENTRIES},
};
use crate::memory::mmu::{
    table::TableStore,
    treaty::{LeafAccess, Memory, Privilege, TableFormat, TableLayout, TableMaterial},
};

pub(super) const MAX_LEVELS: usize = 5;

pub(super) const CLAIM_WORDS: usize = TABLE_ENTRIES.div_ceil(u64::BITS as usize);

/// The exact original firmware branch retained by the exclusive CPU root.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct BorrowedBranch {
    pub(super) original: PhysicalAddress,
    pub(super) index: usize,
    pub(super) descriptor: u64,
}

impl InternalFormat {
    /// Supply empty metadata for the root level of this actual CPU format.
    pub fn root<M: TableMaterial>(self) -> TableStore<M, Self> {
        TableStore::new(self, self.levels() - 1)
    }

    /// Check descriptor encoding before spending any private table page.
    pub fn accepts_page(
        self,
        address: InternalAddress,
        physical: PhysicalAddress,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> bool {
        address.get().is_multiple_of(PAGE_BYTES)
            && physical.get().is_multiple_of(PAGE_BYTES)
            && self.index(address, 0).is_some()
            && !(privilege == Privilege::User && !self.user_branches())
            && self
                .encode_leaf(physical, 0, privilege, access, memory)
                .is_some()
    }

    pub(crate) fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        self.encode_leaf(address, level, Privilege::Kernel, access, memory)
    }
    pub(super) fn normal_leaf(
        self,
        address: PhysicalAddress,
        privilege: Privilege,
        access: LeafAccess,
    ) -> Option<u64> {
        if privilege == Privilege::User && !self.editable_user() {
            return None;
        }
        self.encode_leaf(address, 0, privilege, access, Memory::Normal)
    }
    pub(super) fn indices(
        self,
        address: InternalAddress,
        top: usize,
    ) -> Option<[usize; MAX_LEVELS]> {
        let mut indices = [0; MAX_LEVELS];
        for (level, index) in indices.get_mut(..=top)?.iter_mut().enumerate() {
            *index = self.index(address, level)?;
        }
        Some(indices)
    }
}

// All admitted Internal profiles use one natively aligned 4 KiB table
// shape. The ISA encoders and comparisons retain their own A/D rules.
unsafe impl TableFormat for InternalFormat {
    type Entry = u64;
    type PrivateEntry = descriptor::Descriptor;
    type RootBorrow = Option<BorrowedBranch>;
    type Claims = [u64; CLAIM_WORDS];

    fn layout(self, level: usize) -> Option<TableLayout> {
        (level < self.levels()).then_some(TableLayout {
            bytes: PAGE_BYTES,
            alignment: PAGE_BYTES as usize,
            entries: TABLE_ENTRIES,
        })
    }

    fn addresses_table(self, level: usize, address: u64) -> bool {
        TableFormat::branch(self, level, address).is_some()
    }

    fn claims(self, _level: usize) -> Self::Claims {
        [0; CLAIM_WORDS]
    }

    fn claimed(self, claims: &Self::Claims, index: usize) -> bool {
        claims[index / 64] & (1 << (index % 64)) != 0
    }

    fn borrowed(self, root: Self::RootBorrow, index: usize) -> bool {
        root.is_some_and(|branch| branch.index == index)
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

    fn branch(self, level: usize, address: u64) -> Option<u64> {
        self.layout(level)?;
        InternalFormat::branch(&self, PhysicalAddress::new(address))
    }

    fn matches_branch(self, level: usize, address: u64, entry: u64) -> bool {
        self.layout(level).is_some()
            && InternalFormat::matches_branch(&self, PhysicalAddress::new(address), entry)
    }
}
