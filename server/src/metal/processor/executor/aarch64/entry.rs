use core::arch::asm;

use crate::metal::{
    platform::description::treaty::devicetree::{Error, Node},
    processor::{
        description::{
            aarch64::{
                cpu::{AFFINITY_MASK, Aarch64Cpus},
                status,
            },
            cpu::Cpu,
        },
        execution::terminal::aarch64::vectors,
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
    let id: usize;
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) id, options(nomem,nostack)) };
    id & AFFINITY_MASK as usize
}

pub(in crate::metal::processor) fn matches_identity(processor: usize) -> bool {
    boot_identity() == processor
}

/// Actual EL1 vector base. Observe only after confirming the exception level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::metal) struct Entry {
    pub(in crate::metal) vector: usize,
}

fn at_el1() -> bool {
    let level: usize;
    unsafe { asm!("mrs {}, CurrentEL", out(reg) level, options(nostack, nomem, preserves_flags)) };
    status::CurrentEl::from_bits(level).el1()
}

/// Actual ordinary kernel stack selection and all four exception masks.
/// This is an observation, not a local-protection or execution receipt.
pub(in crate::metal) fn masked_stack() -> bool {
    if !at_el1() {
        return false;
    }
    let (mask, select): (usize, usize);
    unsafe {
        asm!("mrs {}, DAIF", "mrs {}, SPSel", out(reg) mask, out(reg) select,
             options(nostack, nomem, preserves_flags))
    };
    status::Daif::from_bits(mask).all_masked()
        && status::StackSelect::from_bits(select).uses_sp_el1()
}

/// The selected native entry-control implementation.
pub(in crate::metal::processor) struct Native;

// The entry readback and initial requirements describe the actual native profile.
unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        if !at_el1() {
            return None;
        }
        let vector: usize;
        unsafe {
            asm!("mrs {}, VBAR_EL1", out(reg) vector, options(nostack, nomem, preserves_flags))
        };
        Some(Entry { vector })
    }

    fn initial() -> Option<Self::Controls> {
        if !masked_stack() {
            return None;
        }
        Some(Entry {
            vector: vectors as *const () as usize,
        })
    }
}
