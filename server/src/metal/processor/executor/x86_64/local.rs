//! Native local address and stack controls.

use super::super::registers;
use core::{cell::OnceCell, ptr};

use crate::metal::processor::{
    executor::local::Executor,
    treaty::local::{LocalAddress, LocalRegisters},
};

use super::minor::Launch;

/// Original resident storage addressed by the native local register.
pub(in crate::metal::processor::executor) struct Storage {
    pub(in crate::metal::processor::executor) executor: Executor,
    launch: OnceCell<Launch>,
}

// Only the entering processor initializes this record, before publishing GS.
// Later access is through its verified ordinary local storage. Other CPUs
// may retain the static material address but never read or write Launch.
unsafe impl Sync for Storage {}

impl Storage {
    pub(in crate::metal::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
            launch: OnceCell::new(),
        }
    }

    pub(super) fn launch(&self) -> Option<Launch> {
        self.launch.get().copied()
    }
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
        // Capture the actual original startup relation before ordinary access.
        assert!(storage.launch.set(Launch::observe()).is_ok());
        unsafe { registers::chosen().install(ptr::from_ref(storage).expose_provenance()) };
    }

    fn stack_pointer() -> usize {
        registers::chosen().stack_pointer()
    }
}

/// Clear the inherited local register before installing the trusted entry.
pub(in crate::metal) unsafe fn clear_local() {
    unsafe { registers::chosen().install(0) };
}
