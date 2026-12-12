//! CPU translation geometry. Mode identifiers retain their published values.

use crate::memory::mmu::sv;
use crate::model::{InternalAddress, InternalRange, PageSize};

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
        match self {
            Self::Sv39 => 3,
            Self::Sv48 => 4,
            Self::Sv57 => 5,
        }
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
}
