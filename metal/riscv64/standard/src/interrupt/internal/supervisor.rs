//! Actual supervisor interrupt and Sstc CSRs.

use core::arch::asm;
use metal::interrupt::treaty::reception::registers::SupervisorRegisters;

use metal::interrupt::treaty::reception::supervisor::Cause;
pub struct Supervisor;

unsafe impl SupervisorRegisters for Supervisor {
    fn mask(cause: Cause) -> usize {
        crate::interrupt::description::mask(cause)
    }
    fn decode(raw: usize) -> Option<Cause> {
        crate::interrupt::description::decode(raw)
    }

    unsafe fn enabled() -> usize {
        let enabled;
        unsafe { asm!("csrr {}, sie", out(reg) enabled, options(nostack, nomem)) };
        enabled
    }

    unsafe fn set_enabled(mask: usize, enabled: bool) {
        unsafe {
            if enabled {
                asm!("csrs sie, {}", in(reg) mask, options(nostack));
            } else {
                asm!("csrc sie, {}", in(reg) mask, options(nostack));
            }
        }
    }

    unsafe fn pending() -> usize {
        let pending;
        unsafe { asm!("csrr {}, sip", out(reg) pending, options(nostack, nomem)) };
        pending
    }

    unsafe fn clear_software() {
        unsafe { asm!("csrci sip, 2", options(nostack)) };
    }

    unsafe fn comparison() -> u64 {
        let count;
        unsafe { asm!("csrr {}, 0x14d", out(reg) count, options(nostack)) };
        count
    }

    unsafe fn set_comparison(count: u64) {
        unsafe { asm!("csrw 0x14d, {}", in(reg) count, options(nostack)) };
    }
}
