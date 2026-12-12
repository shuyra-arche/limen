//! EL1 stage-one, 4 KiB granule, 48-bit VA and up to 48-bit output addresses.
//! As in the other internal encoders, level zero denotes the base page.

use crate::model::{InternalAddress, InternalRange};

/// Actual EL1 translation registers, also inherited at secondary startup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Root {
    Lower,
    Upper,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Format {
    pub(super) root: Root,
    pub(super) physical_bits: u8,
    pub(super) mair: u64,
}

impl Format {
    /// Record the profile qualified by the native control interpreter.
    ///
    /// # Safety
    /// The supplied width, walk and memory attributes must satisfy the
    /// architecture's supported translation profile for these controls.
    pub const unsafe fn qualified(root: Root, physical_bits: u8, mair: u64) -> Self {
        Self {
            root,
            physical_bits,
            mair,
        }
    }
    pub const fn root(self) -> Root {
        self.root
    }

    /// The entire untagged address must belong to this root’s 48-bit region.
    pub fn is_canonical(self, address: InternalAddress) -> bool {
        let upper = match self.root {
            Root::Lower => 0,
            Root::Upper => 0xffff,
        };
        address.get() >> 48 == upper
    }

    pub fn is_canonical_range(self, range: InternalRange) -> bool {
        self.is_canonical(range.start())
            && self.is_canonical(InternalAddress::new(range.end().get() - 1))
    }

    pub fn index(self, address: InternalAddress, level: usize) -> Option<usize> {
        (level < 4 && self.is_canonical(address))
            .then(|| ((address.get() >> (12 + 9 * level)) & 0x1ff) as usize)
    }

    pub const fn physical_bits(self) -> u8 {
        self.physical_bits
    }
    pub const fn mair(self) -> u64 {
        self.mair
    }
}
