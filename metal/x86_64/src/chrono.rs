//! Native serialized TSC observation of the executing processor.

use core::arch::asm;

pub struct Tsc;

// CPUID serializes the executing processor's original TSC observation.
unsafe impl metal::chrono::CounterRead for Tsc {
    unsafe fn read() -> u64 {
        unsafe { read_tsc() }
    }
}

/// # Safety
/// TSC access is admitted in the original execution context. The processor
/// retains its original rate, offset and time domain.
#[inline]
pub unsafe fn read_tsc() -> u64 {
    let count;
    // CPUID serializes the observation without a vendor-specific LFENCE rule.
    unsafe {
        asm!(
            "mov r8, rbx",
            "xor eax, eax",
            "cpuid",
            "rdtsc",
            "shl rdx, 32",
            "or rax, rdx",
            "mov r9, rax",
            "xor eax, eax",
            "cpuid",
            "mov rbx, r8",
            out("eax") _,
            out("ecx") _,
            out("edx") _,
            out("r8") _,
            out("r9") count,
            options(nostack),
        )
    };
    count
}
