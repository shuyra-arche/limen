//! A verified native timer reception, retaining the exact live capture.

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
use core::time::Duration;

use crate::processor::treaty::Interrupt;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
use crate::{
    chrono::treaty::{Clock, Deadline},
    processor::treaty::ProcessorId,
};

/// The original expired native timer whose delivery has actually been
/// accepted and stopped. A one-shot countdown expiry is not proof that its
/// separate reference deadline was reached. The native owner retains any
/// unfinished clearing obligation; this is not a timing bound, a stop
/// permission or an actual departure.
#[must_use]
pub struct TimerReceipt<'frame> {
    #[cfg_attr(
        not(any(limen_image = "elf", limen_image = "pecoff")),
        expect(
            dead_code,
            reason = "only an actual native timer receives an interrupt"
        )
    )]
    capture: Interrupt<'frame>,
}

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl<'frame> TimerReceipt<'frame> {
    /// Issue the original accepted timer reception.
    ///
    /// # Safety
    /// The interrupt owner has verified the original native timer expiry,
    /// actual reception and stopped delivery for this capture. Every remaining
    /// native effect is retained by its original owner.
    pub unsafe fn accepted(capture: Interrupt<'frame>) -> Self {
        Self { capture }
    }

    pub fn processor(&self) -> ProcessorId {
        self.capture.processor()
    }

    pub fn interrupt(&self) -> &Interrupt<'frame> {
        &self.capture
    }

    pub(crate) fn interrupt_mut(&mut self) -> &mut Interrupt<'frame> {
        &mut self.capture
    }

    /// Use the admitted reference even on a relative-timer IRQ. A future
    /// Tock still bounds the next comparison; after it is due the dispatcher
    /// must recover control before the business wait can actually complete.
    pub fn retry_deadline<'clock>(
        &self,
        clock: &'clock Clock,
        delay: Duration,
        next_wait: Option<Deadline<'_>>,
    ) -> Option<Deadline<'clock>> {
        if delay.is_zero() {
            return None;
        }
        let now = clock.sample_on_interrupt(&self.capture)?;
        let retry = now.after(delay)?;
        let Some(wait) = next_wait else {
            return Some(retry);
        };
        let wait = clock.count_for(wait)?;
        Some(if wait > now.count() {
            clock.deadline(wait.min(clock.count_for(retry)?))
        } else {
            retry
        })
    }
}
