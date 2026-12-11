//! Native interrupt masking, restoration and admitted wait.

use core::arch::asm;

use metal::processor::Masking;

const IRQ_FIQ: usize = 0b0011;

/// Original mask saved by this native protection boundary.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Mask(usize);

pub struct Native;

// The native mask and restoration are paired on the admitted processor.
unsafe impl Masking for Native {
    type Mask = Mask;

    unsafe fn mask() -> Self::Mask {
        let previous;
        unsafe {
            asm!(
                "mrs {}, daif",
                "msr daifset, #{mask}",
                out(reg) previous,
                mask = const IRQ_FIQ,
                options(nostack),
            )
        };
        Mask(previous)
    }

    unsafe fn restore(Mask(previous): Self::Mask) {
        unsafe { asm!("msr daif, {}", in(reg) previous, options(nostack)) };
    }
}

/// Wait once in the admitted EL1 profile with local IRQ/FIQ masks set.
///
/// # Safety
/// WFI is permitted, and the original wake source remains enabled at the
/// interrupt controller until the ordinary owner rechecks it.
pub unsafe fn wait_for_interrupt() {
    unsafe { asm!("dsb sy", "wfi", options(nostack, preserves_flags)) };
}
