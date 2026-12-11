//! Native local address and stack controls.

use super::super::registers;
use core::{mem::offset_of, ptr};
use metal::processor::local::ExtensionWindow;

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
#[repr(C)]
pub(in crate::metal::processor::executor) struct Storage {
    native: ExtensionWindow,
    pub(in crate::metal::processor::executor) executor: Executor,
    supervisor: Delivery,
}

const _: () = assert!(offset_of!(Storage, native) == 0);
pub(in crate::metal::processor) const EXTENSION_WINDOW: usize = ExtensionWindow::EXTENSION_WINDOW;

impl Storage {
    pub(in crate::metal::processor::executor) const fn new() -> Self {
        Self {
            native: ExtensionWindow::new(),
            executor: Executor::new(),
            supervisor: Delivery::new(),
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
    ordinary_storage().is_some_and(|resident| unsafe { resident.native.integer() })
}

pub(in crate::metal::processor::executor) struct Native;

// The local register names the exact supplied resident storage.
unsafe impl LocalAddress for Native {
    type Storage = Storage;

    fn address() -> usize {
        unsafe { registers::chosen().address() }
    }
}

// Startup installs this same storage and observes the actual machine stack.
unsafe impl LocalRegisters for Native {
    unsafe fn install(storage: &'static Self::Storage) {
        let address = ptr::from_ref(storage).expose_provenance();
        unsafe { registers::chosen().install(address) };
    }

    fn stack_pointer() -> usize {
        registers::chosen().stack_pointer()
    }
}
