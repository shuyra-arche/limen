//! Native time CSR of the executing hart.

pub struct Time;

// The original executing hart's TIME CSR provides the Platform timebase.
unsafe impl metal::chrono::CounterRead for Time {
    unsafe fn read() -> u64 {
        unsafe { read_time() }
    }
}

/// # Safety
/// The admitted execution environment permits the time CSR read on this hart.
#[inline]
pub unsafe fn read_time() -> u64 {
    let count;
    unsafe { core::arch::asm!("rdtime {}", out(reg) count, options(nostack, nomem)) };
    count
}
