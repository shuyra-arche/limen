//! Native interrupt masking, restoration and admitted wait.

use core::arch::asm;

use metal::processor::Masking;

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

/// Wait once in the admitted supervisor profile. The caller retains the
/// individually enabled wake sources and tests the original work afterward.
///
/// # Safety
/// WFI is permitted here and the processor's global IRQ dispatch is masked.
pub unsafe fn wait_for_interrupt() {
    unsafe { asm!("wfi", options(nostack)) };
}
