//! Original PSCI description, transport selection and admitted calls.

use crate::description::treaty::devicetree::{DeviceTree, Error, NodeId};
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
struct Call {
    conduit: Conduit,
    provider: TypeId,
    cpu_on: unsafe fn(Conduit, usize, *const (), usize) -> Result<(), isize>,
    cpu_off: unsafe fn(Conduit, PsciVersion) -> PsciError,
    affinity: unsafe fn(Conduit, usize, bool) -> Result<(), PsciError>,
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
impl Call {
    fn new<P: Smccc>(conduit: Conduit) -> Self {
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

/// The original device-tree PSCI node and the conduit it describes.
#[derive(Clone, Copy, Debug)]
pub struct PsciDescription<'a> {
    source: NodeId<'a>,
    conduit: Conduit,
    minimum: PsciVersion,
}

impl<'a> PsciDescription<'a> {
    pub fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let mut description = None;
        for node in tree.nodes() {
            if !node.compatible(b"arm,psci-1.0")? && !node.compatible(b"arm,psci-0.2")? {
                continue;
            }
            if !node.enabled()? {
                continue;
            }
            let conduit = match node.property(b"method")? {
                Some(b"hvc\0") => Conduit::Hvc,
                Some(b"smc\0") => Conduit::Smc,
                None => return Err(Error::Missing),
                Some(_) => return Err(Error::Unsupported),
            };
            if description.is_some() {
                return Err(Error::Conflict);
            }
            description = Some(Self {
                source: node.id(),
                conduit,
                minimum: if node.compatible(b"arm,psci-1.0")? {
                    PsciVersion { major: 1, minor: 0 }
                } else {
                    PsciVersion { major: 0, minor: 2 }
                },
            });
        }
        Ok(description)
    }

    pub fn source(self) -> NodeId<'a> {
        self.source
    }

    pub fn conduit(self) -> Conduit {
        self.conduit
    }

    /// Minimum version declared by the original firmware binding.
    pub fn minimum_version(self) -> PsciVersion {
        self.minimum
    }
}

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
impl PsciDescription<'_> {
    /// Query the live PSCI version and the calls required by this boot path.
    ///
    /// # Safety
    /// The caller must establish that this conduit reaches PSCI from the
    /// current exception level through `P`, the image's selected transport.
    /// The description and call endpoint refer to the same platform.
    pub unsafe fn verify<P: Smccc>(self) -> Result<Psci, PsciError> {
        let call = Call::new::<P>(self.conduit);
        let version = unsafe { P::verify(self.conduit, self.minimum_version()) }?;
        Ok(Psci { call, version })
    }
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
    call: Call,
    version: PsciVersion,
}

impl Psci {
    pub fn version(self) -> PsciVersion {
        self.version
    }

    #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
    pub(crate) unsafe fn cpu_on(
        self,
        processor: usize,
        entry: *const (),
        context: usize,
    ) -> Result<(), isize> {
        unsafe { (self.call.cpu_on)(self.call.conduit, processor, entry, context) }
    }

    /// Leave the calling PE through PSCI CPU_OFF. The survivor must observe
    /// the original affinity in the OFF state before relying on departure.
    ///
    /// # Safety
    /// Own the local PE's shutdown and settle or independently transfer all
    /// original locks, readers, entry and device effects before departing.
    #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
    pub unsafe fn stop_current(self) -> Result<!, PsciError> {
        Err(unsafe { (self.call.cpu_off)(self.call.conduit, self.version) })
    }

    /// Check the current PSCI state of a described affinity at level zero.
    ///
    /// # Safety
    /// The caller must have verified the conduit and the target affinity's scope.
    #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
    pub unsafe fn verify_affinity(self, affinity: usize, online: bool) -> Result<(), PsciError> {
        unsafe { (self.call.affinity)(self.call.conduit, affinity, online) }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsciError {
    Firmware(i32),
    Version,
    Affinity,
}
