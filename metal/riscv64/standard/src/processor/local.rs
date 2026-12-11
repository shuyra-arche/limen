//! RV64 resident prefix and local register operations.

use core::arch::asm;
pub use metal::processor::local::ExtensionWindow as NativePrefix;

pub struct Registers;

// Supervisor entry uses TP for the original resident storage. OpenSBI
// supplies the boot hart separately in the entry ABI.
unsafe impl metal::processor::local::Registers for Registers {
    unsafe fn address() -> usize {
        address()
    }
    unsafe fn install(address: usize) {
        unsafe { install(address) };
    }
    fn stack_pointer() -> usize {
        stack_pointer()
    }
    unsafe fn firmware_identity() -> Option<usize> {
        None
    }
}

/// Read the original resident address installed in the local register.
pub fn address() -> usize {
    let local;
    // Keep the read ordered with transfers to and from other processors.
    unsafe { asm!("mv {}, tp", out(reg) local, options(nostack)) };
    local
}

/// # Safety
/// Only the entering processor may install its own original resident storage.
/// The address must be a valid exposed address, with the native prefix first.
pub unsafe fn install(address: usize) {
    unsafe { asm!("mv tp, {}", in(reg) address, options(nostack)) };
}

pub fn stack_pointer() -> usize {
    let sp;
    unsafe { asm!("mv {}, sp", out(reg) sp, options(nomem, nostack)) };
    sp
}
