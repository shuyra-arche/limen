//! Four-level IA-32e page tables. Level zero is the 4 KiB leaf.

use crate::model::{InternalAddress, InternalRange};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Format {
    pub(super) physical_bits: u8,
    pub(super) gigabyte: bool,
    pub(super) pat: u64,
    pub(super) user_branches: bool,
}

impl Format {
    /// Record the profile qualified by the native control interpreter.
    ///
    /// # Safety
    /// The supplied width, walk and memory attributes must satisfy the
    /// architecture's supported translation profile for these controls.
    pub const unsafe fn qualified(physical_bits: u8, gigabyte: bool, pat: u64) -> Self {
        Self {
            physical_bits,
            gigabyte,
            pat,
            user_branches: false,
        }
    }
    pub fn is_canonical(self, address: InternalAddress) -> bool {
        let raw = address.get();
        ((raw << 16) as i64 >> 16) as u64 == raw
    }

    pub fn is_canonical_range(self, range: InternalRange) -> bool {
        let first = range.start();
        let last = InternalAddress::new(range.end().get() - 1);
        self.is_canonical(first) && self.is_canonical(last) && first.get() >> 63 == last.get() >> 63
    }

    pub fn index(self, address: InternalAddress, level: usize) -> Option<usize> {
        (level < 4 && self.is_canonical(address))
            .then(|| ((address.get() >> (12 + 9 * level)) & 0x1ff) as usize)
    }

    pub const fn physical_bits(self) -> u8 {
        self.physical_bits
    }
    pub const fn gigabyte(self) -> bool {
        self.gigabyte
    }
    pub const fn pat(self) -> u64 {
        self.pat
    }
    /// # Safety
    /// The original owner must have established User leaf authority
    /// and excluded User access in all borrowed firmware branches.
    pub const unsafe fn with_user_branches(mut self, enabled: bool) -> Self {
        self.user_branches = enabled;
        self
    }

    pub const fn user_branches(self) -> bool {
        self.user_branches
    }
}
