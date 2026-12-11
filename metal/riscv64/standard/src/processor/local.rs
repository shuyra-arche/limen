//! RV64 resident prefix and local register operations.

use core::{arch::asm, cell::UnsafeCell, mem::offset_of};

/// Resident fields accessed by the masked assembly and IRQ prefixes.
#[repr(C)]
pub struct NativePrefix {
    extension: UnsafeCell<usize>,
}

impl NativePrefix {
    pub const EXTENSION_WINDOW: usize = offset_of!(Self, extension);

    pub const fn new() -> Self {
        Self {
            extension: UnsafeCell::new(0),
        }
    }

    /// # Safety
    /// Only the owning ordinary processor may read its installed prefix.
    pub unsafe fn integer(&self) -> bool {
        unsafe { self.extension.get().read() == 0 }
    }
}

impl Default for NativePrefix {
    fn default() -> Self {
        Self::new()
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
