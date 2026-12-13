//! Original EL1 virtual timer comparator.

use crate::interrupt::internal::timer::operations::{Comparator, TimerControl};
use core::arch::asm;

pub struct VirtualComparator;

const ENABLE: u64 = 1;
const MASK: u64 = 2;
const PENDING: u64 = 4;

unsafe impl Comparator for VirtualComparator {
    unsafe fn control() -> TimerControl {
        let bits: u64;
        unsafe { asm!("mrs {}, cntv_ctl_el0", out(reg) bits, options(nostack, nomem)) };
        TimerControl {
            enabled: bits & ENABLE != 0,
            masked: bits & MASK != 0,
            asserted: bits & PENDING != 0,
        }
    }

    unsafe fn compare() -> u64 {
        let target;
        unsafe { asm!("mrs {}, cntv_cval_el0", out(reg) target, options(nostack, nomem)) };
        target
    }

    unsafe fn arm(target: u64) {
        unsafe {
            asm!(
                "msr cntv_cval_el0, {target}",
                "msr cntv_ctl_el0, {enable}",
                "isb",
                target = in(reg) target,
                enable = in(reg) ENABLE,
                options(nostack, preserves_flags)
            )
        };
    }

    unsafe fn mask() {
        unsafe {
            asm!("msr cntv_ctl_el0, {}", "isb", in(reg) MASK, options(nostack, preserves_flags))
        };
    }
}
