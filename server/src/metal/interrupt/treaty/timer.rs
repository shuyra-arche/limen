//! A verified native timer reception, retaining the exact live capture.

use crate::metal::processor::treaty::{Interrupt, ProcessorId};

/// The original expired native timer whose delivery has actually been
/// accepted and stopped. A one-shot countdown expiry is not proof that its
/// separate reference deadline was reached. The native owner retains any
/// unfinished clearing obligation; this is not a timing bound, a stop
/// permission or an actual departure.
#[must_use]
pub struct TimerReceipt<'frame> {
    capture: Interrupt<'frame>,
}

impl<'frame> TimerReceipt<'frame> {
    /// Issue the original accepted timer reception.
    ///
    /// # Safety
    /// The interrupt owner has verified the original native timer expiry,
    /// actual reception and stopped delivery for this capture. Every remaining
    /// native effect is retained by its original owner.
    pub(in crate::metal::interrupt) unsafe fn accepted(capture: Interrupt<'frame>) -> Self {
        Self { capture }
    }

    pub(in crate::metal) fn processor(&self) -> ProcessorId {
        self.capture.processor()
    }

    pub(in crate::metal) fn into_interrupt(self) -> Interrupt<'frame> {
        self.capture
    }
}
