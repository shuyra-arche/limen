//! Native frequency and virtual counter registers of the executing PE.

use core::arch::asm;

/// # Safety
/// The executing processor permits the admitted CNTFRQ_EL0 read.
#[inline]
pub unsafe fn counter_frequency() -> u64 {
    let frequency;
    unsafe { asm!("mrs {}, CNTFRQ_EL0", out(reg) frequency, options(nomem, nostack)) };
    frequency
}

/// # Safety
/// The executing processor permits CNTVCT_EL0 access and retains its original
/// admitted virtual counter offset and domain.
#[inline]
pub unsafe fn read_virtual_count() -> u64 {
    let count;
    unsafe { asm!("mrs {}, CNTVCT_EL0", out(reg) count, options(nomem, nostack)) };
    count
}
