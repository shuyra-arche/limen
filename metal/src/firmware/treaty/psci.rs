//! Describe and verify the exact PSCI conduit used by platform consumers.

pub use super::super::psci::{Conduit, Psci, PsciDescription, PsciError, PsciVersion};
use crate::description::treaty::devicetree::{DeviceTree, Error, Node, NodeId};
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
use crate::firmware::psci::{Call, Smccc};

/// Interpret the original CPU node's firmware start method. This is only
/// a binding declaration, not proof of a live conduit or startup authority.
pub fn starts_with_psci(node: &Node<'_, '_>) -> Result<bool, Error> {
    Ok(node.property(b"enable-method")? == Some(b"psci\0"))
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

impl Psci {
    pub fn version(self) -> PsciVersion {
        self.version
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
