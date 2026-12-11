//! Native interrupt masking, restoration and admitted wait.

use core::arch::asm;

use metal::processor::{Idle, Masking};

const SIE: usize = 1 << 1;

/// Original mask saved by this native protection boundary.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Mask(usize);

pub struct Native;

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

// Locally enabled pending interrupts wake WFI with supervisor dispatch masked.
unsafe impl Idle for Native {
    unsafe fn wait_for_interrupt() {
        unsafe { asm!("wfi", options(nostack)) };
    }
}
