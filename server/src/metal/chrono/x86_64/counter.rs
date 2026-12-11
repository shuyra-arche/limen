//! Local TSC admission and native reading.

use core::{marker::PhantomData, num::NonZeroU64};
use metal::chrono::CounterRead;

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
    /// The current execution privilege must permit TSC access and `R` reads
    /// this processor's TSC with the original ordering. The image preserves
    /// its domain and enumerated rate while the clock is live. TSC writes,
    /// changed offset or scale and migration require a new admission.
    pub unsafe fn admit<R: CounterRead>(description: TscDescription) -> Result<Self, Failure> {
        let processor = description.processor;
        let bound = unsafe { Clock::bind::<Invariant<R>>(processor, &description) };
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
struct Invariant<R>(PhantomData<R>);

unsafe impl<R: CounterRead> Register for Invariant<R> {
    type Description<'source> = TscDescription;
    type Failure = Failure;

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        if TscDescription::describe()? != *description {
            return Err(Failure::Context);
        }
        description.frequency()
    }

    unsafe fn read() -> u64 {
        unsafe { R::read() }
    }
}
