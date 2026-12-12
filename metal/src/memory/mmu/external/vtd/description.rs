//! Original legacy VT-d capability registers and their interpreted limits.

use super::{
    Error,
    translation::{Format, Visibility},
};

/// The original capability words of one physical remapping unit.
/// A supported description is not ownership or an active translation root.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Description {
    version: u32,
    capability: u64,
    extended: u64,
}

impl Description {
    pub const fn describe(version: u32, capability: u64, extended: u64) -> Result<Self, Error> {
        // Preserve the original legacy-only admission conditions.
        if version >> 4 != 1
            || capability & 7 == 7
            || capability & (1 << 4) != 0
            || extended & (1 << 43) != 0
            || capability & (0x1f << 8) == 0
        {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            version,
            capability,
            extended,
        })
    }

    pub const fn source(self) -> (u32, u64, u64) {
        (self.version, self.capability, self.extended)
    }

    pub const fn supports_39(self) -> bool {
        self.capability & (1 << 9) != 0 && ((self.capability >> 16) & 0x3f) >= 38
    }

    pub(super) fn format(self, host_address_bits: u8, visibility: Visibility) -> Format {
        Format {
            visibility,
            domain_limit: 1u32 << (4 + 2 * (self.capability & 7)).min(16),
            address_mask: ((1u64 << host_address_bits.min(52)) - 1) & !0xfff,
        }
    }

    pub(super) const fn iotlb_base(self) -> usize {
        (((self.extended >> 8) & 0x3ff) * 16) as usize
    }

    pub(super) const fn fault_base(self) -> usize {
        ((self.capability >> 24) & 0x3ff) as usize * 16
    }

    pub(super) const fn fault_count(self) -> usize {
        ((self.capability >> 40) & 0xff) as usize + 1
    }

    pub(super) const fn drain(self) -> u64 {
        ((self.capability >> 54) & 3) << 48
    }
}
