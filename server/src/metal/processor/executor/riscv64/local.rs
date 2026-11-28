//! Native local address and stack controls.

use core::arch::asm;

use crate::metal::{
    interrupt::riscv64::internal::supervisor::Delivery,
    processor::{
        executor::local::{Executor, ordinary_storage},
        treaty::ProcessorId,
    },
};

/// Original resident storage addressed by the native local register.
pub(in crate::metal::processor::executor) struct Storage {
    pub(in crate::metal::processor::executor) executor: Executor,
    supervisor: Delivery,
}

impl Storage {
    pub(in crate::metal::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
            supervisor: Delivery::new(),
        }
    }
}

// Only the verified owning processor may reach the supervisor delivery.
// The resident address is installed once; other CPUs cannot access its slot.
unsafe impl Sync for Storage {}

/// Return the original interrupt-owned delivery record of this ordinary CPU.
pub(in crate::metal) fn current_delivery() -> Option<(ProcessorId, &'static Delivery)> {
    let resident = ordinary_storage()?;
    Some((resident.executor.identity(), &resident.supervisor))
}

pub(in crate::metal::processor::executor) fn local_address() -> usize {
    let local;
    // A resumed continuation may run on another hart, so keep this read
    // ordered with calls that transfer its context.
    unsafe { asm!("mv {}, tp", out(reg) local, options(nostack)) };
    local
}

pub(in crate::metal::processor::executor) unsafe fn install_local(address: usize) {
    unsafe { asm!("mv tp, {}", in(reg) address, options(nostack)) };
}

pub(crate) fn stack_pointer() -> usize {
    let sp: usize;
    unsafe { asm!("mv {}, sp", out(reg) sp, options(nomem, nostack)) };
    sp
}
