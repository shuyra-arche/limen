//! Shared supervisor and IOMMU PTE fields.
use metal::memory::mmu::sv::PageNumber;

pub(super) trait Pte {
    fn branch(self) -> u64;
    fn leaf(self, flags: u64) -> u64;
}
impl Pte for PageNumber {
    fn branch(self) -> u64 {
        self.get() << 10 | VALID
    }

    fn leaf(self, flags: u64) -> u64 {
        self.branch() | flags
    }
}

const VALID: u64 = 1;
pub(super) const READ: u64 = 1 << 1;
pub(super) const WRITE: u64 = 1 << 2;
pub(super) const EXECUTE: u64 = 1 << 3;
pub(super) const USER: u64 = 1 << 4;
pub(super) const ACCESSED: u64 = 1 << 6;
pub(super) const DIRTY: u64 = 1 << 7;
