//! A clock observation from the verified local machine entry.

use core::time::Duration;

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
use crate::processor::treaty::Interrupt;
use crate::processor::treaty::{ProcessorId, try_current_processor};

use super::super::counter::{
    Counter,
    rate::{Rounding::Floor, duration, later_count},
};
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
use super::counter::BindError;
use super::counter::Register;

/// One admitted local counter with a checked fixed conversion rate.
#[must_use]
pub struct Clock {
    counter: Counter,
}

impl Clock {
    /// Bind a counter under an independently verified processor entry.
    /// This does not install a local processor or grant ordinary sampling.
    ///
    /// # Safety
    /// The caller maintains the original register access, processor identity
    /// and read eligibility through the lifetime of this clock.
    pub unsafe fn from_register<R: Register>(
        processor: ProcessorId,
        description: &R::Description<'_>,
    ) -> Result<Self, R::Failure> {
        let counter = unsafe { Counter::register::<R>(processor, description) }?;
        Ok(Self { counter })
    }

    /// Observe the admitted register at a verified entry outside ordinary execution.
    ///
    /// # Safety
    /// The entry has established the actual current processor and read eligibility.
    pub unsafe fn sample_at(&self, current: ProcessorId) -> Option<Sample<'_>> {
        Sample::reported(&self.counter, current)
    }

    /// The processor on which this counter was admitted.
    pub fn processor(&self) -> usize {
        self.counter.processor().get()
    }

    pub fn frequency(&self) -> core::num::NonZeroU64 {
        self.counter.frequency()
    }
}

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl Clock {
    /// Bind the original native source and its checked nominal rate.
    ///
    /// # Safety
    /// The source's hardware access, identity, rate and continuity conditions
    /// hold on this processor and remain valid for every later observation.
    pub unsafe fn bind<R: Register>(
        processor: ProcessorId,
        description: &R::Description<'_>,
    ) -> Result<Self, BindError<R::Failure>> {
        if try_current_processor() != Some(processor) {
            return Err(BindError::Context);
        }
        let clock = unsafe { Self::from_register::<R>(processor, description) }
            .map_err(BindError::Source)?;
        if try_current_processor() != Some(processor) {
            return Err(BindError::Context);
        }
        Ok(clock)
    }

    /// # Safety
    /// The exclusive mapping must retain the admitted physical counter and
    /// its actual rate. Reads may only observe this original counter.
    pub unsafe fn bind_mapped(
        processor: ProcessorId,
        frequency: core::num::NonZeroU64,
        window: crate::memory::access::treaty::register::RegisterWindow<'static>,
        observe: fn(&crate::memory::access::treaty::register::RegisterWindow<'_>) -> Option<u64>,
    ) -> Result<Self, crate::memory::access::treaty::register::RegisterWindow<'static>> {
        if try_current_processor() != Some(processor) {
            return Err(window);
        }
        Ok(Self {
            counter: Counter::mapped(processor, frequency, window, observe),
        })
    }

    /// Sample the original counter after the native entry has verified its
    /// current processor. This does not grant ordinary protection or a Turn.
    pub fn sample_on_interrupt(&self, interrupt: &Interrupt<'_>) -> Option<Sample<'_>> {
        unsafe { self.sample_at(interrupt.processor()) }
    }
}

impl Clock {
    /// Read a local count with the original counter and its admitted rate.
    pub fn sample(&self) -> Option<Sample<'_>> {
        Sample::reported(&self.counter, try_current_processor()?)
    }

    /// Request an absolute native comparison in this admitted clock domain.
    /// This raw target is not an observation, an expiry or a stop receipt.
    /// The original Timer still validates the target and its live obligations.
    /// Ordinary elapsed-time requests use Sample::after instead.
    pub fn deadline(&self, count: u64) -> Deadline<'_> {
        Deadline::issued(&self.counter, count)
    }

    /// Recover the comparison count for this exact native counter.
    pub fn count_for(&self, deadline: Deadline<'_>) -> Option<u64> {
        deadline.count_for(&self.counter)
    }
}

/// A raw observation from the original admitted counter.
#[derive(Clone, Copy)]
pub struct Sample<'clock> {
    counter: &'clock Counter,
    count: u64,
}

impl<'clock> Sample<'clock> {
    fn reported(counter: &'clock Counter, current: ProcessorId) -> Option<Self> {
        Some(Self {
            counter,
            count: counter.observe(current)?,
        })
    }

    /// The actual native count of this observation, not calibrated time.
    pub fn count(self) -> u64 {
        self.count
    }

    pub(super) fn count_for(self, clock: &Clock) -> Option<u64> {
        core::ptr::eq(self.counter, &clock.counter).then_some(self.count)
    }

    /// Elapsed time rounded down to a nanosecond. Stale ordering, another
    /// counter or a wrapped counter fails instead of implying calibration.
    pub fn elapsed_since(self, earlier: Self) -> Option<Duration> {
        if !core::ptr::eq(self.counter, earlier.counter) {
            return None;
        }
        Some(duration(
            self.count().checked_sub(earlier.count())?,
            self.counter.frequency(),
            Floor,
        ))
    }

    /// A later comparison for the same original counter. Rounds up so the
    /// number is never earlier than the requested elapsed duration.
    pub fn after(self, delay: Duration) -> Option<Deadline<'clock>> {
        let count = later_count(self.count(), self.counter.frequency(), delay)?;
        Some(Deadline::issued(self.counter, count))
    }
}

/// An exact comparison target for its original counter.
#[derive(Clone, Copy)]
pub struct Deadline<'clock> {
    counter: &'clock Counter,
    count: u64,
}

impl<'clock> Deadline<'clock> {
    pub(super) const fn issued(counter: &'clock Counter, count: u64) -> Self {
        Self { counter, count }
    }

    /// Recover a comparison only within its original counter.
    pub(super) fn count_for(self, counter: &Counter) -> Option<u64> {
        core::ptr::eq(self.counter, counter).then_some(self.count)
    }
}

#[cfg(test)]
#[path = "../../../tests/chrono/clock.rs"]
mod tests;

#[cfg(test)]
#[path = "../../../tests/chrono/meter.rs"]
mod meter_tests;
