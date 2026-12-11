use super::super::registers;
use crate::metal::{
    platform::description::treaty::devicetree::{Error, Node},
    processor::{
        description::{aarch64::cpu::Aarch64Cpus, cpu::Cpu},
        execution::aarch64::terminal::vectors,
        treaty::entry::EntryControl,
    },
};

impl<'a> Aarch64Cpus<'a> {
    /// Find the enabled declaration belonging to the executing PE.
    ///
    /// # Safety
    /// Run in a privileged AArch64 context that can read MPIDR_EL1.
    pub unsafe fn current(&self) -> Result<Cpu<Node<'_, 'a>>, Error> {
        self.cpu(boot_identity() as u64)
            .filter(Cpu::enabled)
            .ok_or(Error::Missing)
    }
}

pub(crate) fn boot_identity() -> usize {
    unsafe { registers::chosen().firmware_identity() }.expect("AArch64 firmware identity")
}

pub(in crate::metal::processor) fn matches_identity(processor: usize) -> bool {
    boot_identity() == processor
}

/// Actual EL1 vector base. Observe only after confirming the exception level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::metal) struct Entry {
    pub(in crate::metal) vector: usize,
}

/// Actual ordinary kernel stack selection and all four exception masks.
/// This is an observation, not a local-protection or execution receipt.
pub(in crate::metal) fn masked_stack() -> bool {
    (super::startup().masked_stack)()
}

/// The selected native entry-control implementation.
pub(in crate::metal::processor) struct Native;

// The entry readback and initial requirements describe the actual native profile.
unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        let vector = (super::startup().vector)()?;
        Some(Entry { vector })
    }

    fn initial() -> Option<Self::Controls> {
        if !masked_stack() {
            return None;
        }
        Some(Entry {
            vector: vectors() as *const () as usize,
        })
    }
}
