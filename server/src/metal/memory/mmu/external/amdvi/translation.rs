//! Native AMD-Vi host translation root and 4 KiB leaf encoding.

use limen_treaty::model::PhysicalAddress;

const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

/// The host paging mode already admitted by the DTE encoder. This value
/// describes a format; it neither installs a root nor grants device access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Format {
    levels: u8,
}

impl Format {
    pub const fn new(levels: u8) -> Option<Self> {
        match levels {
            1..=3 => Some(Self { levels }),
            _ => None,
        }
    }

    fn page(address: PhysicalAddress) -> Option<u64> {
        let address = address.get();
        (address != 0 && address & !ADDRESS == 0).then_some(address)
    }

    pub(super) fn root(self, address: PhysicalAddress) -> Option<u64> {
        Some(Self::page(address)? | (u64::from(self.levels) << 9) | 3 | (3 << 61))
    }

    /// A present, readable and writable 4 KiB terminal entry in the existing
    /// host translation format. The owner supplies and retains the actual page.
    pub fn read_write_leaf(self, frame: PhysicalAddress) -> Option<u64> {
        Some(Self::page(frame)? | (3 << 61) | 1)
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/metal/memory/mmu/x86_64/external/amdvi/translation.rs"]
mod tests;
