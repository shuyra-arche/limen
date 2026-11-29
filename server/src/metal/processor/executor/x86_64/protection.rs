//! Native interrupt masking, restoration and admitted wait.

use core::arch::asm;

use crate::metal::processor::description::x86_64::status;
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
        unsafe { asm!("pushfq", "cli", "pop {}", out(reg) previous) };
        Mask(usize::from(
            !status::Flags::from_bits(previous).interrupts_masked(),
        ))
    }

    unsafe fn restore(Mask(previous): Self::Mask) {
        if previous != 0 {
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

/// Wait once from a masked ordinary entry. Interrupt delivery begins after
/// HLT because STI delays maskable delivery through the next instruction.
///
/// # Safety
/// The original runtime entry and its wake sources remain admitted. The
/// caller retains no protection or borrow which the IRQ can reach.
pub(in crate::metal) unsafe fn wait_for_interrupt() {
    unsafe { asm!("sti", "hlt", "cli", options(nostack)) };
}
