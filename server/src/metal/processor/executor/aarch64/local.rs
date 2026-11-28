//! Native local address and stack controls.

use core::arch::asm;

use crate::metal::processor::executor::local::Executor;

/// Original resident storage addressed by the native local register.
pub(in crate::metal::processor::executor) struct Storage {
    pub(in crate::metal::processor::executor) executor: Executor,
}

impl Storage {
    pub(in crate::metal::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
        }
    }
}

pub(in crate::metal::processor::executor) fn local_address() -> usize {
    let address;
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) address, options(nostack)) };
    address
}

pub(in crate::metal::processor::executor) unsafe fn install_local(address: usize) {
    unsafe { asm!("msr tpidr_el1, {}", "isb", in(reg) address, options(nostack)) };
}

pub(crate) fn stack_pointer() -> usize {
    let sp: usize;
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack)) };
    sp
}
