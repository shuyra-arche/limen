//! Native AMD-Vi host translation root and 4 KiB leaf encoding.

use crate::metal::memory::mmu::external::table::{DeviceAccess, DeviceFormat};
use core::sync::atomic::{Ordering, fence};
use limen_treaty::model::{ExternalAddress, PhysicalAddress};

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
        self.leaf_word(frame, DeviceAccess::ReadWrite)
    }
}

// The admitted AMD host table uses coherent, 4 KiB pages and nine index
// bits per level. The next-level field in a directory entry is the number
// of levels still to walk. A zero next level denotes a terminal page.
unsafe impl DeviceFormat for Format {
    fn levels(self) -> usize {
        usize::from(self.levels)
    }

    fn accepts_iova(self, address: ExternalAddress) -> bool {
        address.get() >> (12 + 9 * self.levels) == 0
    }

    fn table_page(self, address: PhysicalAddress) -> bool {
        Self::page(address).is_some()
    }

    fn branch_word(self, level: usize, child: PhysicalAddress) -> Option<u64> {
        if level == 0 || level >= self.levels() {
            return None;
        }
        Some(Self::page(child)? | ((level as u64) << 9) | (3 << 61) | 1)
    }

    fn leaf_word(self, frame: PhysicalAddress, access: DeviceAccess) -> Option<u64> {
        let rights: u64 = match access {
            DeviceAccess::Read => 1,
            DeviceAccess::Write => 2,
            DeviceAccess::ReadWrite => 3,
        };
        Some(Self::page(frame)? | (rights << 61) | 1)
    }

    unsafe fn publish(self, _: *const u8, _: usize) {
        // The controller admits only coherent RAM, including page tables.
        fence(Ordering::SeqCst);
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/metal/memory/mmu/x86_64/external/amdvi/translation.rs"]
mod tests;
