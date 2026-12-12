//! Sv39 and nested Sv39/Sv39x4 for unprivileged device requests with no process ID.

use super::{Error, PhysicalAddress, Profile};
use crate::mmu::sv::{ACCESSED, DIRTY, Pte, READ, USER, WRITE};
use metal::memory::mmu::sv::{PAGE_BYTES, PageNumber};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    ReadWrite,
}

/// A 4 KiB guest-physical page in the 41-bit Sv39x4 input space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestPage(u64);

impl GuestPage {
    pub fn new(bytes: u64) -> Result<Self, Error> {
        if bytes >= 1 << 41 || !bytes.is_multiple_of(PAGE_BYTES) {
            return Err(Error::Address);
        }
        Ok(Self(bytes / PAGE_BYTES))
    }

    pub const fn branch(self) -> u64 {
        (self.0 << 10) | 1
    }

    pub const fn leaf(self, access: Access) -> u64 {
        self.branch() | access.flags()
    }
}

impl Access {
    const fn flags(self) -> u64 {
        READ | USER
            | ACCESSED
            | match self {
                Self::Read => 0,
                Self::ReadWrite => DIRTY | WRITE,
            }
    }
}

/// A direct first-stage root or the complete two-stage translation identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Roots {
    Single(PhysicalAddress),
    Nested {
        first: GuestPage,
        second: PhysicalAddress,
        gscid: u16,
    },
}

impl From<PhysicalAddress> for Roots {
    fn from(root: PhysicalAddress) -> Self {
        Self::Single(root)
    }
}

impl Roots {
    pub(super) fn guest(self) -> Option<(u16, PhysicalAddress)> {
        match self {
            Self::Single(_) => None,
            Self::Nested { gscid, second, .. } => Some((gscid, second)),
        }
    }

    pub(super) fn words(self, profile: Profile) -> Result<(u64, u64), Error> {
        const SV39: u64 = 8 << 60;
        match self {
            Self::Single(root) => Ok((0, SV39 | profile.page(root)?.get())),
            Self::Nested {
                first,
                second,
                gscid,
            } => {
                if !profile.sv39x4 {
                    return Err(Error::Mode);
                }
                if profile.address_bits < 14 || !second.get().is_multiple_of(4 * PAGE_BYTES) {
                    return Err(Error::Address);
                }
                let ppn = profile.page(second)?.get();
                Ok((SV39 | (u64::from(gscid) << 44) | ppn, SV39 | first.0))
            }
        }
    }
}

/// Structural first-stage format of an admitted little-endian Sv39 IOMMU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sv39 {
    address_bits: u32,
}

impl Sv39 {
    pub fn from_profile(profile: Profile) -> Result<Self, Error> {
        if !profile.sv39 || !profile.little_endian_tables || profile.address_bits < 12 {
            return Err(Error::Mode);
        }
        Ok(Self {
            address_bits: profile.address_bits.min(56),
        })
    }

    fn page(self, address: PhysicalAddress) -> Result<PageNumber, Error> {
        if address.get() >> self.address_bits != 0 {
            return Err(Error::Address);
        }
        PageNumber::new(address, PAGE_BYTES).ok_or(Error::Address)
    }

    pub(super) fn branch_entry(self, child: PhysicalAddress) -> Result<u64, Error> {
        Ok(self.page(child)?.branch())
    }

    pub(super) fn leaf_entry(self, frame: PhysicalAddress, access: Access) -> Result<u64, Error> {
        Ok(self.page(frame)?.leaf(access.flags()))
    }
}

impl Profile {
    fn page(&self, address: PhysicalAddress) -> Result<PageNumber, Error> {
        Sv39::from_profile(*self)?.page(address)
    }

    pub fn branch(&self, child: PhysicalAddress) -> Result<u64, Error> {
        Sv39::from_profile(*self)?.branch_entry(child)
    }

    /// 4 KiB leaf, unprivileged data access, eager A/D, no executable or
    /// global translation. Sv39 cannot encode write-only access.
    pub fn leaf(&self, frame: PhysicalAddress, access: Access) -> Result<u64, Error> {
        Sv39::from_profile(*self)?.leaf_entry(frame, access)
    }
}
