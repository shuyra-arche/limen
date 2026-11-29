//! Architectural capabilities described by ID_AA64PFR0_EL1.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Floating {
    Absent,
    Base,
    Half,
}

impl Floating {
    const fn decode(bits: u64) -> Option<Self> {
        match bits & 0xf {
            0 => Some(Self::Base),
            1 => Some(Self::Half),
            15 => Some(Self::Absent),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GicInterface {
    Absent,
    Version3Or4,
    Version41,
}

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

    /// The two fields are independent facts. Execution checks whether their
    /// combination permits its actual save shape.
    pub const fn floating(self) -> Option<Floating> {
        Floating::decode(self.0 >> 16)
    }

    pub const fn simd(self) -> Option<Floating> {
        Floating::decode(self.0 >> 20)
    }

    pub const fn gic_interface(self) -> Option<GicInterface> {
        match (self.0 >> 24) & 0xf {
            0 => Some(GicInterface::Absent),
            1 => Some(GicInterface::Version3Or4),
            3 => Some(GicInterface::Version41),
            _ => None,
        }
    }

    pub const fn scalable_vector(self) -> Option<bool> {
        match (self.0 >> 32) & 0xf {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// Positive capability facts only. Reserved encodings are not support;
    /// the individual field queries preserve the distinction from absence.
    pub const fn has(self, extension: Aarch64Extension) -> bool {
        match extension {
            Aarch64Extension::Float => {
                matches!(self.floating(), Some(Floating::Base | Floating::Half))
            }
            Aarch64Extension::HalfPrecision => matches!(self.floating(), Some(Floating::Half)),
            Aarch64Extension::AdvSimd => matches!(self.simd(), Some(Floating::Base | Floating::Half)),
            Aarch64Extension::SimdHalfPrecision => matches!(self.simd(), Some(Floating::Half)),
            Aarch64Extension::ScalableVector => matches!(self.scalable_vector(), Some(true)),
            Aarch64Extension::GicSystemRegisters => matches!(
                self.gic_interface(),
                Some(GicInterface::Version3Or4 | GicInterface::Version41)
            ),
        }
    }
}
