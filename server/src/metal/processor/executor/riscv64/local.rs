//! Native local address and stack controls.

use core::{arch::asm, ptr};

use crate::metal::{
    interrupt::riscv64::internal::supervisor::Delivery,
    processor::{
        executor::local::{Executor, ordinary_storage},
        treaty::{
            ProcessorId,
            local::{LocalAddress, LocalRegisters},
        },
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

pub(in crate::metal::processor::executor) struct Native;

// The local register names the exact supplied resident storage.
unsafe impl LocalAddress for Native {
    type Storage = Storage;

    fn address() -> usize {
        let local;
        // A resumed continuation may run on another hart, so keep this read
        // ordered with calls that transfer its context.
        unsafe { asm!("mv {}, tp", out(reg) local, options(nostack)) };
        local
    }
}

// Startup installs this same storage and observes the actual machine stack.
unsafe impl LocalRegisters for Native {
    unsafe fn install(storage: &'static Self::Storage) {
        let address = ptr::from_ref(storage).expose_provenance();
        unsafe { asm!("mv tp, {}", in(reg) address, options(nostack)) };
    }

    fn stack_pointer() -> usize {
        let sp: usize;
        unsafe { asm!("mv {}, sp", out(reg) sp, options(nomem, nostack)) };
        sp
    }
}
