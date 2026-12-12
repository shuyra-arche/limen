//! Privileged counter admission and frequency inspection on the executing PE.

use core::{
    marker::PhantomData,
    num::{NonZeroU32, NonZeroU64},
};
use metal::chrono::CounterFrequency;

use super::description::GenericCounter;
use {
    crate::metal::{
        chrono::treaty::{
            Clock,
            counter::{BindError, Register},
        },
        processor::treaty::ProcessorId,
    },
    metal::description::treaty::devicetree::{Error, NodeId},
};

/// Original virtual counter and its firmware scope for the native comparator.
#[must_use]
pub struct VirtualCounter<'tree> {
    source: NodeId<'tree>,
    clock: Clock,
}

impl<'tree> VirtualCounter<'tree> {
    /// Admit the local virtual counter sourced by this descriptor.
    ///
    /// # Safety
    /// The caller establishes EL1 access to CNTVCT_EL0 and CNTFRQ_EL0 and
    /// retains the admitted virtual time domain while the clock is used.
    /// `R` supplies those counters for the described source. A changed
    /// virtual offset requires a new admission.
    pub unsafe fn admit<R: CounterFrequency>(
        description: GenericCounter<'tree>,
        processor: usize,
    ) -> Result<Self, Error> {
        let processor = ProcessorId::new(processor);
        let bound = unsafe { Clock::bind::<Virtual<R>>(processor, &description) };
        let clock = bound.map_err(|error| match error {
            BindError::Context => Error::Conflict,
            BindError::Source(error) => error,
        })?;
        Ok(Self {
            source: description.source,
            clock,
        })
    }

    pub fn source(&self) -> NodeId<'tree> {
        self.source
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

// The original DT source is the virtual counter's admission input. Its
// declared rate is checked against the actual local frequency register.
struct Virtual<R>(PhantomData<R>);

unsafe impl<R: CounterFrequency> Register for Virtual<R> {
    type Description<'source> = GenericCounter<'source>;
    type Failure = Error;

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        let frequency = unsafe { R::frequency() };
        let frequency = u32::try_from(frequency)
            .ok()
            .and_then(NonZeroU32::new)
            .ok_or(Error::Range)?;
        if description
            .frequency
            .is_some_and(|described| described != frequency)
        {
            return Err(Error::Conflict);
        }
        Ok(frequency.into())
    }

    unsafe fn read() -> u64 {
        unsafe { R::read() }
    }
}
