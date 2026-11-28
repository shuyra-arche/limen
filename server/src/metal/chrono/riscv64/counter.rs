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

    pub fn hart(&self) -> u64 {
        self.clock.processor() as u64
    }

    pub fn hertz(&self) -> u32 {
        // This source is admitted only from the original u32 timebase rate.
        u32::try_from(self.clock.frequency().get()).expect("RISC-V timebase rate")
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
