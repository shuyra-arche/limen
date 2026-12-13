#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
use core::any::TypeId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conduit {
    Hvc,
    Smc,
}

/// The native PSCI protocol for an image-selected SMCCC conduit.
///
/// # Safety
/// Use the exact conduit and preserve SMCCC call ordering, feature admission,
/// signed error results and the level-zero affinity semantics.
pub unsafe trait Smccc: 'static {
    /// # Safety
    /// The original description must identify the executing PE's conduit.
    unsafe fn verify(conduit: Conduit, minimum: PsciVersion) -> Result<PsciVersion, PsciError>;
    /// # Safety
    /// Own the admitted target, its entry code, and all retained startup inputs.
    unsafe fn cpu_on(
        conduit: Conduit,
        processor: usize,
        entry: *const (),
        context: usize,
    ) -> Result<(), isize>;
    /// # Safety
    /// Own the departure of the calling PE and transfer outstanding obligations.
    unsafe fn cpu_off(conduit: Conduit, version: PsciVersion) -> PsciError;
    /// # Safety
    /// Retain the admitted endpoint and exact target affinity.
    unsafe fn affinity(conduit: Conduit, affinity: usize, online: bool) -> Result<(), PsciError>;
    /// # Safety
    /// Own platform shutdown on the confirmed conduit.
    unsafe fn system_off(conduit: Conduit);
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[derive(Clone, Copy, Debug)]
pub(super) struct Call {
    pub(super) conduit: Conduit,
    provider: TypeId,
    cpu_on: unsafe fn(Conduit, usize, *const (), usize) -> Result<(), isize>,
    pub(super) cpu_off: unsafe fn(Conduit, PsciVersion) -> PsciError,
    pub(super) affinity: unsafe fn(Conduit, usize, bool) -> Result<(), PsciError>,
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
impl Call {
    pub(super) fn new<P: Smccc>(conduit: Conduit) -> Self {
        Self {
            provider: TypeId::of::<P>(),
            conduit,
            cpu_on: P::cpu_on,
            cpu_off: P::cpu_off,
            affinity: P::affinity,
        }
    }
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
impl Psci {
    pub(crate) unsafe fn cpu_on(
        self,
        processor: usize,
        entry: *const (),
        context: usize,
    ) -> Result<(), isize> {
        unsafe { (self.call.cpu_on)(self.call.conduit, processor, entry, context) }
    }
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
impl PartialEq for Call {
    fn eq(&self, other: &Self) -> bool {
        self.conduit == other.conduit && self.provider == other.provider
    }
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
impl Eq for Call {}

impl Conduit {
    /// Request SYSTEM_OFF through the image-selected transport.
    ///
    /// # Safety
    /// The caller has verified the native conduit and owns platform shutdown.
    pub unsafe fn system_off<P: Smccc>(self) {
        unsafe { P::system_off(self) };
    }
}

use crate::description::treaty::devicetree::NodeId;

/// The original device-tree PSCI node and the conduit it describes.
#[derive(Clone, Copy, Debug)]
pub struct PsciDescription<'a> {
    pub(in crate::firmware) source: NodeId<'a>,
    pub(in crate::firmware) conduit: Conduit,
    pub(in crate::firmware) minimum: PsciVersion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsciVersion {
    pub major: u16,
    pub minor: u16,
}

/// An admitted PSCI call endpoint. Actual target ownership remains separate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Psci {
    #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
    pub(in crate::firmware) call: Call,
    pub(in crate::firmware) version: PsciVersion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsciError {
    Firmware(i32),
    Version,
    Affinity,
}
