//! Device and coherent-memory ordering on the executing hart.

use core::arch::asm;

pub struct Barrier;

unsafe impl metal::memory::register::DeviceBarrier for Barrier {
    fn synchronize() {
        unsafe { asm!("fence iorw, iorw", options(nostack)) };
    }
}
