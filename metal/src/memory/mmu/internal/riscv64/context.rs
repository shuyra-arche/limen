//! Opaque SATP readback. Installation authority stays with LocalContext.
use super::format::Format;
use crate::model::PhysicalAddress;

/// # Safety
/// Encode only aligned, representable, ASID-zero paged roots. Decode must
/// reject every unsupported mode and tag, and be the exact inverse of encode.
pub unsafe trait Satp {
    fn encode(mode: Format, root: PhysicalAddress) -> Option<u64>;
    fn decode(bits: u64) -> Option<(Format, PhysicalAddress)>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context(pub(super) u64);

impl Context {
    pub const BARE: Self = Self(0);

    /// Preserve all bits of a hardware readback, including unsupported values.
    /// This observation cannot establish installation authority.
    ///
    /// # Safety
    /// Supply the exact SATP readback from the executing hart. A value
    /// outside the supported profiles is only valid for observation.
    pub const unsafe fn observed(bits: u64) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Qualify an encoder result without granting access to the register.
    pub fn paged_with<S: Satp>(mode: Format, root: PhysicalAddress) -> Option<Self> {
        S::encode(mode, root).map(Self)
    }

    pub fn from_bits_with<S: Satp>(bits: u64) -> Option<Self> {
        (bits == Self::BARE.0 || S::decode(bits).is_some()).then_some(Self(bits))
    }
}

#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl Context {
    /// Observe through the Image's local provider, then qualify the raw
    /// readback through its SATP decoder. Admission may itself call here.
    pub fn current() -> Option<Self> {
        use crate::memory::mmu::internal::{
            control::Domain, native_installation::NativeInstallation,
        };

        Self::from_bits(unsafe { Domain::observe().ok()? }.bits())
    }

    pub fn paged(mode: Format, root: PhysicalAddress) -> Option<Self> {
        (super::LIMEN_RISCV_TRANSLATION.paged)(mode, root)
    }

    pub fn from_bits(bits: u64) -> Option<Self> {
        (super::LIMEN_RISCV_TRANSLATION.from_bits)(bits)
    }

    fn decoded(self) -> Option<(Format, PhysicalAddress)> {
        (super::LIMEN_RISCV_TRANSLATION.decode)(self.0)
    }
    pub fn mode(self) -> Option<Format> {
        self.decoded().map(|(mode, _)| mode)
    }
    pub fn root(self) -> Option<PhysicalAddress> {
        self.decoded().map(|(_, root)| root)
    }
}
