//! Local TSC admission and native reading.

use core::{arch::asm, num::NonZeroU64};

use super::description::{Failure, TscDescription};
use crate::metal::chrono::treaty::{
    Clock,
    counter::{BindError, Register},
};

/// The original invariant TSC on the bound local processor.
#[must_use]
pub struct Tsc {
    clock: Clock,
}

impl Tsc {
    /// Admit a TSC with an architectural CPUID.15H rate or a qualified
    /// KVM CPUID timing description. The nominal rate is not a timing bound.
    ///
    /// # Safety
    /// The current execution privilege must permit TSC access. The
    /// platform must preserve this processor's TSC domain and its enumerated
    /// rate while the clock is live. TSC writes, offset or scale changes,
    /// and migration to a different time domain require a new admission.
    pub unsafe fn admit(description: TscDescription) -> Result<Self, Failure> {
        let processor = description.processor;
        let bound = unsafe { Clock::bind::<Native>(processor, &description) };
        let clock = bound.map_err(|error| match error {
            BindError::Context => Failure::Context,
            BindError::Source(error) => error,
        })?;
        Ok(Self { clock })
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

// The descriptor owns the CPUID observations. The native operation checks
// their original processor and current facts before accepting the rate.
struct Native;

unsafe impl Register for Native {
    type Description<'source> = TscDescription;
    type Failure = Failure;

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        if TscDescription::describe()? != *description {
            return Err(Failure::Context);
        }
        description.frequency()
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
