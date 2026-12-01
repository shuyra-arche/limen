//! The common live capture and fixed runtime handler relationship.

use core::marker::PhantomData;

use crate::metal::processor::treaty::ProcessorId;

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

/// A captured native event borrowing this layer of the admitted local entry.
pub(crate) enum Capture<'frame> {
    Interrupt(Interrupt<'frame>),
    #[cfg(target_arch = "riscv64")]
    PageFault(super::PageFault<'frame>),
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
