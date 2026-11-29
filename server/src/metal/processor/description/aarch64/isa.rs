//! Architectural features of a supplied ID_AA64PFR0_EL1 observation.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Floating {
    Absent,
    Base,
    Half,
}

/// Feature facts, not proof of current exception-level access.
#[derive(Clone, Copy)]
pub struct Aarch64Isa(u64);

impl Aarch64Isa {
    pub const fn from_pfr0(bits: u64) -> Self {
        Self(bits)
    }

    /// Interpret the matching FP and AdvSIMD fields. Unknown encodings or
    /// conflicting fields are not a supported description.
    pub const fn floating(self) -> Option<Floating> {
        let fp = (self.0 >> 16) & 0xf;
        let simd = (self.0 >> 20) & 0xf;
        if fp != simd {
            return None;
        }
        match fp {
            0 => Some(Floating::Base),
            1 => Some(Floating::Half),
            15 => Some(Floating::Absent),
            _ => None,
        }
    }
}
