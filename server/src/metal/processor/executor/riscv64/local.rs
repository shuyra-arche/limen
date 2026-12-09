//! Native local address and stack controls.

use core::{arch::asm, cell::UnsafeCell, mem::offset_of, ptr};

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
    // Only the masked native install/preserve boundaries and the trusted
    // IRQ prefix access this slot through the admitted local tp.
    extension: UnsafeCell<usize>,
}

pub(in crate::metal::processor) const EXTENSION_WINDOW: usize = offset_of!(Storage, extension);

impl Storage {
    pub(in crate::metal::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
            supervisor: Delivery::new(),
            extension: UnsafeCell::new(0),
        }
    }
}

// Only the verified owning processor may reach the supervisor delivery
// and native extension window. The latter is accessed only by the masked
// assembly boundaries or its non-nesting IRQ prefix. Neither is remote.
unsafe impl Sync for Storage {}

/// Return the original interrupt-owned delivery record of this ordinary CPU.
pub(in crate::metal) fn current_delivery() -> Option<(ProcessorId, &'static Delivery)> {
    let resident = ordinary_storage()?;
    Some((resident.executor.identity(), &resident.supervisor))
}

/// Read the installed address while the original ordinary entry still owns TP.
/// Runtime uses it to bind the next vector to the same resident storage.
pub(in crate::metal::processor) fn trap_storage_address() -> usize {
    Native::address()
}

/// A verified ordinary hart has no native extension window to preserve.
pub(in crate::metal::processor) fn trap_storage_integer() -> bool {
    ordinary_storage().is_some_and(|resident| unsafe { resident.extension.get().read() == 0 })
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
