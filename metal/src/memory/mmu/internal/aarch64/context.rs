//! Copyable local CPU translation controls.

use super::{
    description::{Aarch64Mmu, physical_bits},
    format::{Format, Root},
};

/// Actual EL1 translation registers, also inherited at secondary startup.
/// This snapshot describes controls without granting installation authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    pub mair: u64,
    pub tcr: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub sctlr: u64,
}

impl Controls {
    /// Qualify one untagged 8-bit-ASID, little-endian EL1 root with Normal WB walks and one Inner Shareable domain.
    /// Non-secure EL1, baseline descriptor controls outside TCR_EL1,
    /// stage-one ownership and coherent walks are platform obligations.
    pub fn format(self, root: Root, description: Aarch64Mmu) -> Option<Format> {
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
        Some(Format {
            root,
            physical_bits,
            mair: self.mair,
        })
    }
}
