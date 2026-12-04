//! The common live capture and fixed runtime handler relationship.

use core::marker::PhantomData;

use crate::metal::processor::{
    execution::{backend::continuation::Frame, continuation::Continuation, runtime::Return},
    treaty::{PageFaultReport, ProcessorId, execution::NativeFrame},
};

use super::super::backend::runtime::Native;

/// The actual current interrupt entry, borrowing the original native frame.
/// Neither a processor identity nor a source number constructs this relation.
#[must_use]
pub struct Interrupt<'frame> {
    processor: ProcessorId,
    // Retains the original frame even on targets with no further native read.
    pub(in crate::metal::processor::execution) _native: Native<'frame>,
    local: PhantomData<*mut ()>,
}

impl<'frame> Interrupt<'frame> {
    pub(in crate::metal::processor::execution) fn new(
        processor: ProcessorId,
        native: Native<'frame>,
    ) -> Self {
        Self {
            processor,
            _native: native,
            local: PhantomData,
        }
    }

    pub fn processor(&self) -> ProcessorId {
        self.processor
    }
}

/// A native synchronous fault borrowing its original frame and return slot.
#[must_use]
pub struct PageFault<'frame> {
    pub(in crate::metal::processor::execution) report: PageFaultReport,
    pub(in crate::metal::processor::execution) frame: &'frame mut Frame,
    pub(in crate::metal::processor::execution) returning: &'frame mut Option<Return>,
    pub(in crate::metal::processor::execution) local: PhantomData<*mut ()>,
}

impl PageFault<'_> {
    pub fn report(&self) -> PageFaultReport {
        self.report
    }

    pub(in crate::metal::processor::execution) fn retain(
        self,
        span: core::ops::Range<usize>,
        dispatcher: &'static Continuation,
        continuation: &'static Continuation,
    ) -> bool {
        if !self.frame.valid_for(&span) || self.returning.is_some() {
            return false;
        }
        *self.returning = Some(Return::new(dispatcher, Some(continuation)));
        true
    }
}

/// A captured native event borrowing this layer of the admitted local entry.
pub(crate) enum Capture<'frame> {
    Interrupt(Interrupt<'frame>),
    PageFault(PageFault<'frame>),
}

impl<'frame> From<PageFault<'frame>> for Capture<'frame> {
    fn from(fault: PageFault<'frame>) -> Self {
        Self::PageFault(fault)
    }
}

pub(crate) trait Handler: Sync {
    fn handle(&self, capture: Capture<'_>);
}

/// A resident handler for the original fixed entry.
/// The native runtime separately owns its admitted sources and legal return.
pub struct Entry {
    handler: &'static dyn Handler,
}

impl Entry {
    pub(crate) const fn new(handler: &'static dyn Handler) -> Self {
        Self { handler }
    }

    pub(in crate::metal::processor::execution) fn handle(&self, capture: Capture<'_>) {
        self.handler.handle(capture);
    }
}
