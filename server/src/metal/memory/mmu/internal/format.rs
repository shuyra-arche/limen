//! Native geometry and descriptor rules for owned CPU tables.

use core::mem::MaybeUninit;
use core::ptr::NonNull;
use limen_treaty::model::{ByteLength, PhysicalAddress};
use limen_treaty::model::{InternalAddress, InternalRange};

use super::{
    aarch64,
    descriptor::{self, PAGE_BYTES, TABLE_ENTRIES},
    riscv64, x86_64,
};
use crate::metal::memory::mmu::{
    table::TableStore,
    treaty::{LeafAccess, Memory, Privilege, TableFormat, TableLayout, TableMaterial},
};

const MAX_LEVELS: usize = 5;

pub(super) const CLAIM_WORDS: usize = TABLE_ENTRIES.div_ceil(u64::BITS as usize);

/// The exact original firmware branch retained by the exclusive CPU root.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct BorrowedBranch {
    pub(super) original: PhysicalAddress,
    pub(super) index: usize,
    pub(super) descriptor: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InternalFormat {
    Riscv64(riscv64::format::Format),
    Aarch64(aarch64::format::Format),
    X86_64(x86_64::format::Format),
}

impl InternalFormat {
    /// Supply empty metadata for the root level of this actual CPU format.
    pub const fn root<M: TableMaterial>(self) -> TableStore<M, Self> {
        TableStore::new(self, self.levels() - 1)
    }

    pub(crate) const fn levels(self) -> usize {
        match self {
            Self::Riscv64(format) => format.levels(),
            Self::Aarch64(_) | Self::X86_64(_) => 4,
        }
    }

    pub(crate) fn branch(self, address: PhysicalAddress) -> Option<u64> {
        match self {
            Self::Riscv64(_) => riscv64::format::Format::branch(address),
            Self::Aarch64(format) => format.branch(address),
            Self::X86_64(format) => format.branch(address, Privilege::Kernel),
        }
    }

    pub(crate) fn matches_branch(self, address: PhysicalAddress, observed: u64) -> bool {
        match self {
            Self::X86_64(format) => format.matches_branch(address, observed),
            _ => self.branch(address) == Some(observed),
        }
    }

    pub(crate) fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        match self {
            Self::Riscv64(format) if memory == Memory::Normal => {
                format.leaf(address, level, access)
            }
            Self::Aarch64(format) => format.leaf(address, level, Privilege::Kernel, access, memory),
            Self::X86_64(format) => format.leaf(address, level, Privilege::Kernel, access, memory),
            _ => None,
        }
    }

    pub(super) fn normal_leaf(
        self,
        address: PhysicalAddress,
        privilege: Privilege,
        access: LeafAccess,
    ) -> Option<u64> {
        match (self, privilege) {
            (_, Privilege::Kernel) => self.leaf(address, 0, access, Memory::Normal),
            (Self::Riscv64(format), Privilege::User) => format.user_page(address, access),
            _ => None,
        }
    }

    pub(super) fn admits_user_range(self, range: InternalRange) -> bool {
        match self {
            Self::Riscv64(format @ riscv64::format::Format::Sv39) => {
                range.start().get() != 0 && range.end().get() <= 1 << (format.virtual_bits() - 1)
            }
            _ => false,
        }
    }

    pub(crate) fn is_canonical_range(self, range: InternalRange) -> bool {
        match self {
            Self::Riscv64(format) => format.is_canonical_range(range),
            Self::Aarch64(format) => format.is_canonical_range(range),
            Self::X86_64(format) => format.is_canonical_range(range),
        }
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

    pub(crate) fn index(self, address: InternalAddress, level: usize) -> Option<usize> {
        match self {
            Self::Riscv64(format) => format.index(address, level),
            Self::Aarch64(format) => format.index(address, level),
            Self::X86_64(format) => format.index(address, level),
        }
    }

    pub(crate) fn matches_leaf(self, expected: u64, observed: u64) -> bool {
        match self {
            // This IA-32e profile permits native Accessed/Dirty changes.
            // RISC-V sets A/D eagerly and Arm excludes hardware updates.
            Self::X86_64(format) => format.matches_leaf(expected, observed),
            _ => observed == expected,
        }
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
            bytes: ByteLength::new(PAGE_BYTES),
            alignment: PAGE_BYTES as usize,
            entries: TABLE_ENTRIES,
        })
    }

    fn addresses_table(self, level: usize, address: PhysicalAddress) -> bool {
        self.layout(level).is_some() && self.branch(address).is_some()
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

    fn branch(self, level: usize, address: PhysicalAddress) -> Option<u64> {
        self.layout(level)?;
        self.branch(address)
    }

    fn matches_branch(self, level: usize, address: PhysicalAddress, entry: u64) -> bool {
        self.layout(level).is_some() && self.matches_branch(address, entry)
    }
}
