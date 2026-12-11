//! Native time CSR of the executing hart.

/// # Safety
/// The admitted execution environment permits the time CSR read on this hart.
#[inline]
pub unsafe fn read_time() -> u64 {
    let count;
    unsafe { core::arch::asm!("rdtime {}", out(reg) count, options(nostack, nomem)) };
    count
}
