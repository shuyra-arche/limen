//! A clock observation from the verified local machine entry.

use core::time::Duration;

use crate::metal::processor::treaty::ProcessorId;
#[cfg(limen_target)]
use crate::metal::processor::treaty::{Interrupt, try_current_processor};

use super::super::counter::{
    Counter,
    rate::{Rounding::Floor, duration, later_count},
};
#[cfg(limen_target)]
use super::counter::BindError;
#[cfg(any(limen_target, test))]
use super::counter::Register;

/// One admitted local counter with a checked fixed conversion rate.
#[must_use]
pub struct Clock {
    counter: Counter,
}

impl Clock {
    /// The processor on which this counter was admitted.
    pub fn processor(&self) -> usize {
        self.counter.processor().get()
    }

    pub fn frequency(&self) -> core::num::NonZeroU64 {
        self.counter.frequency()
    }
}

#[cfg(limen_target)]
impl Clock {
    /// Bind the original native source and its checked nominal rate.
    ///
    /// # Safety
    /// The source's hardware access, identity, rate and continuity conditions
    /// hold on this processor and remain valid for every later observation.
    pub(in crate::metal::chrono) unsafe fn bind<R: Register>(
        processor: ProcessorId,
        description: &R::Description<'_>,
    ) -> Result<Self, BindError<R::Failure>> {
        if try_current_processor() != Some(processor) {
            return Err(BindError::Context);
        }
        let bound = unsafe { Counter::register::<R>(processor, description) };
        let counter = bound.map_err(BindError::Source)?;
        if try_current_processor() != Some(processor) {
            return Err(BindError::Context);
        }
        Ok(Self { counter })
    }

    pub(in crate::metal::chrono) fn bind_mapped(
        processor: ProcessorId,
        frequency: core::num::NonZeroU64,
        window: crate::metal::memory::access::treaty::register::RegisterWindow<'static>,
        observe: fn(
            &crate::metal::memory::access::treaty::register::RegisterWindow<'_>,
        ) -> Option<u64>,
    ) -> Result<Self, crate::metal::memory::access::treaty::register::RegisterWindow<'static>> {
        if try_current_processor() != Some(processor) {
            return Err(window);
        }
        Ok(Self {
            counter: Counter::mapped(processor, frequency, window, observe),
        })
    }

    /// Read a local count with the original counter and its admitted rate.
    pub fn sample(&self) -> Option<Sample<'_>> {
        Sample::reported(&self.counter, try_current_processor()?)
    }

    /// Sample the original counter after the native entry has verified its
    /// current processor. This does not grant ordinary protection or a Turn.
    pub(in crate::metal) fn sample_on_interrupt(
        &self,
        interrupt: &Interrupt<'_>,
    ) -> Option<Sample<'_>> {
        Sample::reported(&self.counter, interrupt.processor())
    }

}

#[cfg(any(limen_target, test))]
impl Clock {
    /// Request an absolute native comparison in this admitted clock domain.
    /// This raw target is not an observation, an expiry or a stop receipt.
    /// The original Timer still validates the target and its live obligations.
    /// Ordinary elapsed-time requests use Sample::after instead.
    pub fn deadline(&self, count: u64) -> Deadline<'_> {
        Deadline::issued(&self.counter, count)
    }

    /// Recover the comparison count for this exact native counter.
    pub(crate) fn count_for(&self, deadline: Deadline<'_>) -> Option<u64> {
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
    #[cfg_attr(
        not(any(limen_target, test)),
        expect(
            dead_code,
            reason = "only a native or controlled source provides a count"
        )
    )]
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

    #[cfg(any(limen_target, test))]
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
#[cfg_attr(
    not(any(test, limen_target)),
    expect(
        dead_code,
        reason = "only an available native comparator or its controlled observation inspects the target"
    )
)]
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
    #[cfg_attr(
        not(any(test, limen_target)),
        expect(
            dead_code,
            reason = "only an available native comparator or its controlled observation inspects the target"
        )
    )]
    pub(super) fn count_for(self, counter: &Counter) -> Option<u64> {
        core::ptr::eq(self.counter, counter).then_some(self.count)
    }
}

#[cfg(test)]
#[path = "../../../../tests/metal/chrono/clock.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::controlled_timing;

#[cfg(test)]
#[path = "../../../../tests/metal/chrono/meter.rs"]
mod meter_tests;
