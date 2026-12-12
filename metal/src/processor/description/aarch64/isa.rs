//! Architectural capabilities described by ID_AA64PFR0_EL1.

use super::super::isa::Extensions;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum Aarch64Extension {
    Float = 1 << 0,
    HalfPrecision = 1 << 1,
    AdvSimd = 1 << 2,
    SimdHalfPrecision = 1 << 3,
    ScalableVector = 1 << 4,
    GicSystemRegisters = 1 << 5,
}

/// Original supplied feature register and its interpreted capability facts.
/// Neither the source's provenance nor current access is established here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Aarch64Isa {
    source: u64,
    extensions: Extensions,
}

impl Aarch64Isa {
    pub const fn describe(source: u64) -> Self {
        let mut extensions = Extensions::new(0, 0);
        let fields = [
            (
                Aarch64Extension::Float,
                floating_support(source >> 16, false),
            ),
            (
                Aarch64Extension::HalfPrecision,
                floating_support(source >> 16, true),
            ),
            (
                Aarch64Extension::AdvSimd,
                floating_support(source >> 20, false),
            ),
            (
                Aarch64Extension::SimdHalfPrecision,
                floating_support(source >> 20, true),
            ),
            (
                Aarch64Extension::ScalableVector,
                match (source >> 32) & 0xf {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                },
            ),
            (
                Aarch64Extension::GicSystemRegisters,
                match (source >> 24) & 0xf {
                    0 => Some(false),
                    1 | 3 => Some(true),
                    _ => None,
                },
            ),
        ];
        let mut index = 0;
        while index < fields.len() {
            let (extension, support) = fields[index];
            extensions.record(extension as u16, support);
            index += 1;
        }
        Self { source, extensions }
    }

    pub const fn source(self) -> u64 {
        self.source
    }

    pub const fn supports(self, extension: Aarch64Extension) -> Option<bool> {
        self.extensions.supports(extension as u16)
    }

    pub const fn has(self, extension: Aarch64Extension) -> bool {
        matches!(self.supports(extension), Some(true))
    }
}

const fn floating_support(bits: u64, half: bool) -> Option<bool> {
    match bits & 0xf {
        0 => Some(!half),
        1 => Some(true),
        15 => Some(false),
        _ => None,
    }
}
