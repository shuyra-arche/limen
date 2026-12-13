//! Immutable register operations of the original linked Image entry.

use crate::processor::local::RegisterSet;

unsafe extern "Rust" {
    static LIMEN_PROCESSOR_REGISTERS: RegisterSet;
}

pub(super) fn chosen() -> &'static RegisterSet {
    // The single linked Image supplies these initialized operations before
    // either the major or a minor enters native code.
    unsafe { &LIMEN_PROCESSOR_REGISTERS }
}

use super::backend::local::Storage;
use crate::processor::treaty::local::{LocalAddress, LocalRegisters};

/// A single link between the chosen register operations and the original resident.
pub(super) struct ResidentRegisters;

// Only the installation below can publish the selected storage type.
unsafe impl LocalAddress for ResidentRegisters {
    type Storage = Storage;
    fn address() -> usize {
        unsafe { chosen().address() }
    }
}

unsafe impl LocalRegisters for ResidentRegisters {
    unsafe fn install(storage: &'static Self::Storage) {
        #[cfg(target_arch = "x86_64")]
        storage.prepare();
        // Publish the original stable storage after all local fields are ready.
        unsafe { chosen().install(core::ptr::from_ref(storage).expose_provenance()) };
    }

    fn stack_pointer() -> usize {
        chosen().stack_pointer()
    }
}
