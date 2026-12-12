//! Memory-management capabilities from the supplied ID_AA64MMFR0_EL1.

/// An original feature register and its interpreted stage-one capabilities.
/// Neither the observation nor a supported granule grants root authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Aarch64Mmu {
    source: u64,
    physical_bits: Option<u8>,
    granule_4k: Option<bool>,
}

impl Aarch64Mmu {
    pub const fn describe(mmfr0: u64) -> Self {
        Self {
            source: mmfr0,
            physical_bits: physical_bits((mmfr0 & 15) as u8),
            granule_4k: match (mmfr0 >> 28) & 15 {
                0 | 1 => Some(true),
                15 => Some(false),
                _ => None,
            },
        }
    }

    pub const fn source(self) -> u64 {
        self.source
    }

    /// The reported maximum, not the width of a qualified active format.
    pub const fn physical_bits(self) -> Option<u8> {
        self.physical_bits
    }

    pub const fn supports_4k(self) -> Option<bool> {
        self.granule_4k
    }
}

/// The address-width encoding shared by PARange and the supported IPS values.
/// A consumer must separately qualify the actual descriptor interpretation.
pub(super) const fn physical_bits(encoding: u8) -> Option<u8> {
    match encoding {
        0 => Some(32),
        1 => Some(36),
        2 => Some(40),
        3 => Some(42),
        4 => Some(44),
        5 => Some(48),
        6 => Some(52),
        7 => Some(56),
        _ => None,
    }
}

use metal::memory::mmu::internal::aarch64::{
    context::Controls,
    format::{Format, Root},
};
pub trait Qualify {
    fn format(self, root: Root, description: Aarch64Mmu) -> Option<Format>;
}
impl Qualify for Controls {
    /// Qualify one untagged 8-bit-ASID, little-endian EL1 root with Normal WB walks and one Inner Shareable domain.
    /// Non-secure EL1, baseline descriptor controls outside TCR_EL1,
    /// stage-one ownership and coherent walks are platform obligations.
    fn format(self, root: Root, description: Aarch64Mmu) -> Option<Format> {
        const WALK: u64 = 1 << 8 | 1 << 10 | 3 << 12;
        // TnSZ, EPDn, cacheability, shareability and granule of each walk.
        const FIELDS: u64 = 0xffbf;
        let (shift, granule) = match root {
            Root::Lower => (0, 0),
            Root::Upper => (16, 2 << 14),
        };
        const IPS: u64 = 7 << 32;
        const ENDIAN: u64 = 3 << 24;
        let ips = ((self.tcr & IPS) >> 32) as u8;
        let physical_bits = physical_bits(ips)?;
        let maximum = description.physical_bits()?;
        // Ignore no extension controls in TCR: new address/permission
        // interpretations need their own qualification.
        if self.tcr & !(IPS | FIELDS | (FIELDS << 16)) != 0
            || (self.tcr >> shift) & FIELDS != (16 | WALK | granule)
            || self.sctlr & (1 | ENDIAN) != 1
            || physical_bits > 48
            || physical_bits > maximum
            || description.supports_4k() != Some(true)
        {
            return None;
        }
        Some(unsafe { Format::qualified(root, physical_bits, self.mair) })
    }
}
