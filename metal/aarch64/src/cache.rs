//! Cache cleaning on the admitted AArch64 processor.

use core::arch::asm;

pub struct Cache;

// The two paths deliberately use their distinct native visibility points.
unsafe impl metal::memory::cache::Publication for Cache {
    unsafe fn instructions(start: *const u8, bytes: usize) {
        unsafe { clean_to_unification(start, bytes) };
    }

    unsafe fn device(start: *const u8, bytes: usize) {
        unsafe { clean_to_coherency(start, bytes) };
    }
}

#[inline]
unsafe fn data_lines(start: usize, end: usize) -> impl Iterator<Item = usize> {
    let ctr: usize;
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack)) };
    let stride = 4 << ((ctr >> 16) & 15);
    ((start & !(stride - 1))..end).step_by(stride)
}

/// Complete data-cache cleaning to the point of unification.
///
/// # Safety
/// CTR_EL0 and cache maintenance are admitted. The supplied bytes remain
/// mapped as Normal RAM and protected against concurrent writers.
#[inline]
pub unsafe fn clean_to_unification(start: *const u8, bytes: usize) {
    let start = start.addr();
    let end = start.checked_add(bytes).expect("mapped cache range");
    for address in unsafe { data_lines(start, end) } {
        unsafe { asm!("dc cvau, {}", in(reg) address, options(nostack)) };
    }
    unsafe { asm!("dsb ish", options(nostack)) };
}

/// Complete data-cache cleaning to the point of coherency.
///
/// # Safety
/// CTR_EL0 and cache maintenance are admitted. The supplied bytes remain
/// mapped as Normal RAM and protected against concurrent writers.
#[inline]
pub unsafe fn clean_to_coherency(start: *const u8, bytes: usize) {
    let start = start.addr();
    let end = start.checked_add(bytes).expect("mapped cache range");
    for address in unsafe { data_lines(start, end) } {
        unsafe { asm!("dc cvac, {}", in(reg) address, options(nostack)) };
    }
    unsafe { asm!("dsb sy", options(nostack)) };
}
