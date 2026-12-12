use core::any::TypeId;

pub const SYSTEM_OFF: usize = 0x8400_0008;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conduit {
    Hvc,
    Smc,
}

/// A Platform's actual PSCI transport on the advertised Arm conduit.
///
/// # Safety
/// The implementation performs the exact SMCCC call and result handling for
/// the selected conduit, with the ordering that firmware requires.
pub unsafe trait Smccc: 'static {
    /// # Safety
    /// The caller has established the original firmware endpoint and meets
    /// this call's privilege, input, memory and lifetime conditions.
    unsafe fn invoke(
        conduit: Conduit,
        function: usize,
        first: usize,
        second: usize,
        third: usize,
    ) -> isize;
}

type Invoke = unsafe fn(Conduit, usize, usize, usize, usize) -> isize;

/// An image-selected conduit retained by a specific firmware service.
#[derive(Clone, Copy, Debug)]
pub struct Call {
    invoke: Invoke,
    provider: TypeId,
    conduit: Conduit,
}

impl Call {
    pub fn new<P: Smccc>(conduit: Conduit) -> Self {
        Self {
            invoke: P::invoke,
            provider: TypeId::of::<P>(),
            conduit,
        }
    }

    /// # Safety
    /// Meet the admitted conduit's original firmware and call conditions.
    pub unsafe fn invoke(
        self,
        function: usize,
        first: usize,
        second: usize,
        third: usize,
    ) -> isize {
        unsafe { (self.invoke)(self.conduit, function, first, second, third) }
    }
}

impl PartialEq for Call {
    fn eq(&self, other: &Self) -> bool {
        self.conduit == other.conduit && self.provider == other.provider
    }
}

impl Eq for Call {}

impl Conduit {
    /// Request SYSTEM_OFF through the image-selected transport.
    ///
    /// # Safety
    /// The caller has verified the native conduit and owns platform shutdown.
    pub unsafe fn system_off<P: Smccc>(self) {
        let _ = unsafe { P::invoke(self, SYSTEM_OFF, 0, 0, 0) };
    }
}

use crate::description::treaty::devicetree::NodeId;

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(in crate::firmware) mod native;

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
    #[cfg(all(limen_target, target_arch = "aarch64"))]
    pub(in crate::firmware) call: Call,
    pub(in crate::firmware) version: PsciVersion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsciError {
    Firmware(i32),
    Version,
    Affinity,
}
