//! Direct access to the optional supervisor Sstc comparator.

use core::arch::asm;
use metal::interrupt::treaty::reception::timer::SstcRegisters;

pub struct Sstc;

unsafe impl SstcRegisters for Sstc {
    unsafe fn comparison() -> u64 {
        let count;
        unsafe { asm!("csrr {}, 0x14d", out(reg) count, options(nostack)) };
        count
    }

    unsafe fn set_comparison(count: u64) {
        unsafe { asm!("csrw 0x14d, {}", in(reg) count, options(nostack)) };
    }
}
