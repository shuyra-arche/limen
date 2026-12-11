//! Native frequency and virtual counter registers of the executing PE.

use core::arch::asm;
use metal::chrono::{CounterFrequency, CounterRead};

pub struct VirtualCounter;

// Both accesses refer to the original virtual architectural timebase.
unsafe impl CounterRead for VirtualCounter {
    unsafe fn read() -> u64 {
        unsafe { read_virtual_count() }
    }
}

unsafe impl CounterFrequency for VirtualCounter {
    unsafe fn frequency() -> u64 {
        unsafe { counter_frequency() }
    }
}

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
