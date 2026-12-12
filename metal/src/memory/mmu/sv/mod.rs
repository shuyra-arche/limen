//! Shared RISC-V Sv page geometry and page-table entry fields.

use crate::model::{PageSize, PhysicalAddress};

pub const PAGE_BYTES: u64 = 4096;
const TABLE_ENTRIES: u64 = 512;

pub const fn is_canonical(address: u64, virtual_bits: u32) -> bool {
    let shift = u64::BITS - virtual_bits;
    ((address << shift) as i64 >> shift) as u64 == address
}

pub const fn level_size(level: usize) -> Option<PageSize> {
    if level < 5 {
        PageSize::new(PAGE_BYTES << (9 * level))
    } else {
        None
    }
}

pub const fn index(address: u64, size: PageSize) -> usize {
    ((address / size.get()) % TABLE_ENTRIES) as usize
}

/// The physical page number common to Sv page-table descriptors.
pub struct PageNumber(u64);

impl PageNumber {
    pub const MASK: u64 = (1 << 44) - 1;

    pub fn new(address: PhysicalAddress, alignment: u64) -> Option<Self> {
        let raw = address.get();
        let page = raw / PAGE_BYTES;
        (page <= Self::MASK && raw.is_multiple_of(alignment)).then_some(Self(page))
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}
