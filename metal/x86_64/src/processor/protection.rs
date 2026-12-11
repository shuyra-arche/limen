//! Native interrupt masking, restoration and admitted wait.

use core::arch::asm;

use metal::processor::{Idle, Masking};

const INTERRUPT_ENABLE: usize = 1 << 9;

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
        unsafe { asm!("pushfq", "cli", "pop {}", out(reg) previous) };
        Mask(previous & INTERRUPT_ENABLE)
    }

    unsafe fn restore(Mask(previous): Self::Mask) {
        if previous != 0 {
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

// STI delays maskable delivery through HLT. Re-mask before returning.
unsafe impl Idle for Native {
    unsafe fn wait_for_interrupt() {
        unsafe { asm!("sti", "hlt", "cli", options(nostack)) };
    }
}
