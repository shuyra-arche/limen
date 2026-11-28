//! Native time-register access on the original Hart.

use core::{convert::Infallible, num::NonZeroU64};

use crate::metal::{platform::description::devicetree::NodeId, processor::treaty::ProcessorId};

use super::{
    super::treaty::{Clock, Deadline, counter::Register},
    description::RiscvTimebase,
};

/// Actual read access to the original counter on one admitted Hart.
#[must_use]
pub struct Counter<'a> {
    timebase: RiscvTimebase<'a>,
    clock: Clock,
}

impl<'a> Counter<'a> {
    /// # Safety
    /// The executing Hart has actual time access and the trusted platform
    /// establishes its relationship to the described source. These conditions
    /// must remain valid throughout this use.
    pub unsafe fn admit(timebase: RiscvTimebase<'a>, hart: u64) -> Option<Self> {
        let processor = ProcessorId::new(usize::try_from(hart).ok()?);
        let clock = unsafe { Clock::bind(processor, &timebase) }.ok()?;
        Some(Self { timebase, clock })
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    pub fn source(&self) -> NodeId<'a> {
        self.timebase.source()
    }

    pub fn hart(&self) -> u64 {
        self.clock.processor() as u64
    }

    pub fn hertz(&self) -> u32 {
        self.timebase.hertz()
    }

    pub fn deadline(&self, count: u64) -> Deadline<'_> {
        self.clock.deadline(count)
    }

    pub fn read(&self) -> Option<u64> {
        self.clock.sample().map(|sample| sample.count())
    }
}

// The original CPU-scope description establishes the nominal timebase rate;
// native access and the matching source are requirements of admission.
unsafe impl Register for RiscvTimebase<'_> {
    type Failure = Infallible;

    unsafe fn frequency(&self) -> Result<NonZeroU64, Self::Failure> {
        Ok(self.hertz.into())
    }

    unsafe fn read() -> u64 {
        let count;
        unsafe { core::arch::asm!("rdtime {}", out(reg) count, options(nostack, nomem)) };
        count
    }
}
