//! Native interrupt masking, restoration and admitted wait.

use core::arch::asm;

use crate::metal::processor::description::riscv64::status::SIE;
use crate::metal::processor::treaty::protection::Masking;

/// Original mask saved by this native protection boundary.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub(in crate::metal::processor::executor) struct Mask(usize);

pub(in crate::metal::processor::executor) struct Native;

// The native mask and restoration are paired on the admitted processor.
unsafe impl Masking for Native {
    type Mask = Mask;

    unsafe fn mask() -> Self::Mask {
        let previous: usize;
        unsafe {
            asm!("csrrci {}, sstatus, {mask}", out(reg) previous, mask = const SIE, options(nostack))
        };
        Mask(previous & SIE)
    }

    unsafe fn restore(Mask(previous): Self::Mask) {
        if previous != 0 {
            unsafe { asm!("csrsi sstatus, {mask}", mask = const SIE, options(nostack)) };
        }
    }
}

/// Wait once in the admitted supervisor profile. The caller retains the
/// individually enabled wake sources and tests the original work afterward.
///
/// # Safety
/// WFI is permitted here and the processor's global IRQ dispatch is masked.
#[cfg(limen_firmware = "sbi")]
pub(in crate::metal) unsafe fn wait_for_interrupt() {
    unsafe { asm!("wfi", options(nostack)) };
}
