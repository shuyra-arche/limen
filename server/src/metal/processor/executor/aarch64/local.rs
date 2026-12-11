//! Native local address and stack controls.

use core::ptr;
use metal_aarch64::processor::local;

use crate::metal::processor::{
    executor::local::Executor,
    treaty::local::{LocalAddress, LocalRegisters},
};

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

pub(in crate::metal::processor::executor) struct Native;

// The local register names the exact supplied resident storage.
unsafe impl LocalAddress for Native {
    type Storage = Storage;

    fn address() -> usize {
        unsafe { local::address() }
    }
}

// Startup installs this same storage and observes the actual machine stack.
unsafe impl LocalRegisters for Native {
    unsafe fn install(storage: &'static Self::Storage) {
        let address = ptr::from_ref(storage).expose_provenance();
        unsafe { local::install(address) };
    }

    fn stack_pointer() -> usize {
        local::stack_pointer()
    }
}
