//! Device and coherent-memory ordering on the executing PE.

use core::arch::asm;

pub struct Barrier;

unsafe impl metal::memory::register::DeviceBarrier for Barrier {
    fn synchronize() {
        unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
    }
}
