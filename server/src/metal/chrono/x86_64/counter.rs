//! Local TSC admission and native reading.

use core::{
    arch::{asm, x86_64::__cpuid},
    num::NonZeroU64,
};

use super::description::frequency;
use crate::metal::{
    chrono::treaty::{
        Clock,
        counter::{BindError, Register},
    },
    processor::treaty::try_current_processor,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Context,
    Absent,
    VariableRate,
    Frequency,
}

/// The original invariant TSC on the bound local processor.
#[must_use]
pub struct Tsc {
    clock: Clock,
}

impl Tsc {
    /// Admit a TSC whose nominal rate is established by CPUID.15H.
    ///
    /// # Safety
    /// The current execution privilege must permit TSC access. The
    /// platform must preserve this processor's TSC domain and its enumerated
    /// rate while the clock is live. TSC writes, offset or scale changes,
    /// and migration to a different time domain require a new admission.
    pub unsafe fn admit() -> Result<Self, Failure> {
        let processor = try_current_processor().ok_or(Failure::Context)?;
        let clock = unsafe { Clock::bind(processor, &Probe) }.map_err(|error| match error {
            BindError::Context => Failure::Context,
            BindError::Source(error) => error,
        })?;
        Ok(Self { clock })
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

// This backend obtains its source facts directly from the executing CPU,
// not from a synthetic firmware descriptor.
struct Probe;

unsafe impl Register for Probe {
    type Failure = Failure;

    unsafe fn frequency(&self) -> Result<NonZeroU64, Self::Failure> {
        let basic = __cpuid(0).eax;
        if basic < 1 || __cpuid(1).edx & (1 << 4) == 0 {
            return Err(Failure::Absent);
        }
        if __cpuid(0x8000_0000).eax < 0x8000_0007 || __cpuid(0x8000_0007).edx & (1 << 8) == 0 {
            return Err(Failure::VariableRate);
        }
        if basic < 0x15 {
            return Err(Failure::Frequency);
        }
        let rate = __cpuid(0x15);
        frequency(rate.eax, rate.ebx, rate.ecx).ok_or(Failure::Frequency)
    }

    unsafe fn read() -> u64 {
        let count;
        // CPUID serializes the local observation and preserves ordering
        // without requiring a particular vendor's LFENCE behavior.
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
}
