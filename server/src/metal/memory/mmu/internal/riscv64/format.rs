//! CPU translation formats and native leaf permission encoding.

use crate::metal::memory::mmu::{
    sv::{self, ACCESSED, DIRTY, EXECUTE, PAGE_BYTES, PageNumber, READ, USER, WRITE},
    treaty::LeafAccess,
};
use limen_treaty::model::{InternalAddress, InternalRange, PageSize, PhysicalAddress};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
#[repr(u8)]
pub enum Format {
    Sv39 = 8,
    Sv48 = 9,
    Sv57 = 10,
}

impl Format {
    /// Number of page-table levels. The base page is level zero.
    pub const fn levels(self) -> usize {
        self as usize - 5
    }

    pub const fn virtual_bits(self) -> u32 {
        12 + 9 * self.levels() as u32
    }

    pub const fn is_canonical(self, address: InternalAddress) -> bool {
        sv::is_canonical(address.get(), self.virtual_bits())
    }

    /// Every occupied byte must be in one canonical half. The exclusive
    /// endpoint itself need not be a canonical address.
    pub const fn is_canonical_range(self, range: InternalRange) -> bool {
        let first = range.start();
        let last = InternalAddress::new(range.end().get() - 1);
        self.is_canonical(first) && self.is_canonical(last) && first.get() >> 63 == last.get() >> 63
    }

    /// Leaf size, including superpages at the upper levels.
    pub const fn leaf_size(self, level: usize) -> Option<PageSize> {
        if level < self.levels() {
            sv::level_size(level)
        } else {
            None
        }
    }

    pub const fn index(self, address: InternalAddress, level: usize) -> Option<usize> {
        let Some(size) = self.leaf_size(level) else {
            return None;
        };
        if !self.is_canonical(address) {
            return None;
        }
        Some(sv::index(address.get(), size))
    }

    /// Encode a branch using the base supervisor PTE format.
    pub fn branch(address: PhysicalAddress) -> Option<u64> {
        Some(PageNumber::new(address, PAGE_BYTES)?.branch())
    }

    /// Encode a supervisor-only leaf. Eager A/D bits permit use on Harts
    /// that fault instead of updating them in hardware.
    pub fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        permission: LeafAccess,
    ) -> Option<u64> {
        self.leaf_with_scope(address, level, permission, 0)
    }

    /// Encode one 4 KiB User leaf in the initial Sv39 execution profile.
    /// This provides a descriptor, not a placement or an execution grant.
    pub fn user_page(self, address: PhysicalAddress, access: LeafAccess) -> Option<u64> {
        if self != Self::Sv39 {
            return None;
        }
        self.leaf_with_scope(address, 0, access, USER)
    }

    fn leaf_with_scope(
        self,
        address: PhysicalAddress,
        level: usize,
        permission: LeafAccess,
        scope: u64,
    ) -> Option<u64> {
        let page = PageNumber::new(address, self.leaf_size(level)?.get())?;
        let access = match permission {
            LeafAccess::ReadOnly => READ,
            LeafAccess::ReadWrite => READ | WRITE | DIRTY,
            LeafAccess::ReadExecute => READ | EXECUTE,
        };
        Some(page.leaf(ACCESSED | access | scope))
    }
}
