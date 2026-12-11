//! Native time-register access on the original Hart.

use core::{convert::Infallible, marker::PhantomData, num::NonZeroU64};
use metal::chrono::CounterRead;

use crate::metal::{
    platform::description::treaty::devicetree::NodeId, processor::treaty::ProcessorId,
};

use super::{
    super::treaty::{Clock, counter::Register},
    description::RiscvTimebase,
};

/// Actual read access to the original counter on one admitted Hart.
#[must_use]
pub struct Counter<'a> {
    source: NodeId<'a>,
    clock: Clock,
}

impl<'a> Counter<'a> {
    /// # Safety
    /// The executing Hart has actual time access and `R` reads the timebase
    /// named by `timebase`. The trusted image verifies this relationship and
    /// retains both conditions throughout the clock's use.
    pub unsafe fn admit<R: CounterRead>(timebase: RiscvTimebase<'a>, hart: u64) -> Option<Self> {
        let processor = ProcessorId::new(usize::try_from(hart).ok()?);
        let clock = unsafe { Clock::bind::<Time<R>>(processor, &timebase) }.ok()?;
        Some(Self {
            source: timebase.source(),
            clock,
        })
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    pub fn source(&self) -> NodeId<'a> {
        self.source
    }
}

// The original CPU-scope description establishes the nominal timebase rate;
// native access and the matching source are requirements of admission.
struct Time<R>(PhantomData<R>);

unsafe impl<R: CounterRead> Register for Time<R> {
    type Description<'source> = RiscvTimebase<'source>;
    type Failure = Infallible;

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        Ok(description.hertz.into())
    }

    unsafe fn read() -> u64 {
        unsafe { R::read() }
    }
}
