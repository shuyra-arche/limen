//! Architectural capabilities described by ID_AA64PFR0_EL1.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Aarch64Extension {
    Float,
    HalfPrecision,
    AdvSimd,
    SimdHalfPrecision,
    ScalableVector,
    GicSystemRegisters,
}

/// Original supplied feature register; this value does not establish its
/// provenance or any current exception-level access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Aarch64Isa(u64);

impl Aarch64Isa {
    pub const fn from_pfr0(bits: u64) -> Self {
        Self(bits)
    }

    pub const fn pfr0(self) -> u64 {
        self.0
    }

    /// Whether the supplied architectural encoding declares the extension.
    /// None means the field has an unrecognized encoding, not absence.
    pub const fn supports(self, extension: Aarch64Extension) -> Option<bool> {
        match extension {
            Aarch64Extension::Float => floating_support(self.0 >> 16, false),
            Aarch64Extension::HalfPrecision => floating_support(self.0 >> 16, true),
            Aarch64Extension::AdvSimd => floating_support(self.0 >> 20, false),
            Aarch64Extension::SimdHalfPrecision => floating_support(self.0 >> 20, true),
            Aarch64Extension::ScalableVector => match (self.0 >> 32) & 0xf {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
            Aarch64Extension::GicSystemRegisters => match (self.0 >> 24) & 0xf {
                0 => Some(false),
                1 | 3 => Some(true),
                _ => None,
            },
        }
    }

    /// Unknown encodings cannot establish positive capability facts.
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
