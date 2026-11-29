//! Native time-register access on the original Hart.

use core::{convert::Infallible, num::NonZeroU64};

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
    /// The executing Hart has actual time access and the trusted platform
    /// establishes its relationship to the described source. These conditions
    /// must remain valid throughout this use.
    pub unsafe fn admit(timebase: RiscvTimebase<'a>, hart: u64) -> Option<Self> {
        let processor = ProcessorId::new(usize::try_from(hart).ok()?);
        let clock = unsafe { Clock::bind::<Native>(processor, &timebase) }.ok()?;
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
struct Native;

unsafe impl Register for Native {
    type Description<'source> = RiscvTimebase<'source>;
    type Failure = Infallible;

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        Ok(description.hertz.into())
    }

    unsafe fn read() -> u64 {
        let count;
        unsafe { core::arch::asm!("rdtime {}", out(reg) count, options(nostack, nomem)) };
        count
    }
}
