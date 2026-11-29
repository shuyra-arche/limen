//! The actual RV64 supervisor status fields used by the integer profile.

pub(in crate::metal) const SIE: usize = 1 << 1;
pub(in crate::metal::processor) const SUPERVISOR_PREVIOUS: usize = 1 << 8;
const FS_SHIFT: u32 = 13;
const VS_SHIFT: u32 = 9;
const XS_SHIFT: u32 = 15;
const FIELD: usize = 3;

/// FS and VS may be cleared; XS is a read-only summary of other extensions.
pub(in crate::metal::processor) const FS_MASK: usize = FIELD << FS_SHIFT;
pub(in crate::metal::processor) const VS_MASK: usize = FIELD << VS_SHIFT;
pub(in crate::metal) const WRITABLE_EXTENSIONS: usize = FS_MASK | VS_MASK;
pub(in crate::metal::processor) const EXTENSION_MASK: usize =
    WRITABLE_EXTENSIONS | (FIELD << XS_SHIFT);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Extension {
    Off,
    Initial,
    Clean,
    Dirty,
}

impl Extension {
    const fn from_bits(bits: usize) -> Self {
        match bits & FIELD {
            0 => Self::Off,
            1 => Self::Initial,
            2 => Self::Clean,
            _ => Self::Dirty,
        }
    }
}

/// Interprets the SIE, SPP, FS, VS and XS fields of a supplied sstatus value.
/// Neither the value's provenance nor any live Hart authority is established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status(usize);

impl Status {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn previous_supervisor(self) -> bool {
        self.0 & SUPERVISOR_PREVIOUS != 0
    }

    pub const fn masked(self) -> bool {
        self.0 & SIE == 0
    }

    /// The supplied value's floating-point state, not an ISA capability.
    pub const fn floating(self) -> Extension {
        Extension::from_bits(self.0 >> FS_SHIFT)
    }

    /// The supplied value's vector state, not an ISA capability.
    pub const fn vector(self) -> Extension {
        Extension::from_bits(self.0 >> VS_SHIFT)
    }

    /// The read-only summary of additional extension state.
    pub const fn additional(self) -> Extension {
        Extension::from_bits(self.0 >> XS_SHIFT)
    }

    pub const fn extensions_off(self) -> bool {
        // All writable extension fields must be Off, and the independent
        // read-only summary must also be Off. No write is authorized here.
        self.0 & EXTENSION_MASK == 0
    }
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/description/riscv64/status.rs"]
mod tests;
