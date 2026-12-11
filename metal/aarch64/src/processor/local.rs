//! Native local register and stack operations for admitted EL1 entry.

use core::arch::asm;

pub struct Registers;

pub(super) const AFFINITY_MASK: usize = 0xff00ffffff;

// The admitted EL1 entry uses TPIDR_EL1 and the original MPIDR affinity.
unsafe impl metal::processor::local::Registers for Registers {
    unsafe fn address() -> usize {
        unsafe { address() }
    }
    unsafe fn install(address: usize) {
        unsafe { install(address) };
    }
    fn stack_pointer() -> usize {
        stack_pointer()
    }
    unsafe fn firmware_identity() -> Option<usize> {
        Some(unsafe { affinity() })
    }
}

/// The executing PE's affinity, with MPIDR flags excluded.
///
/// # Safety
/// The caller is executing at an entry that may read MPIDR_EL1.
pub unsafe fn affinity() -> usize {
    let id: usize;
    unsafe { asm!("mrs {}, MPIDR_EL1", out(reg) id, options(nomem, nostack)) };
    id & AFFINITY_MASK
}

/// # Safety
/// The caller is executing an admitted EL1 entry.
pub unsafe fn address() -> usize {
    let address;
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) address, options(nostack)) };
    address
}

/// # Safety
/// Only the entering EL1 processor may publish its own resident address.
pub unsafe fn install(address: usize) {
    unsafe { asm!("msr tpidr_el1, {}", "isb", in(reg) address, options(nostack)) };
}

pub fn stack_pointer() -> usize {
    let sp: usize;
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack)) };
    sp
}
