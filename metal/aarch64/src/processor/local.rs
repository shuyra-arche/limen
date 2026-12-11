//! Native local register and stack operations for admitted EL1 entry.

use core::arch::asm;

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
