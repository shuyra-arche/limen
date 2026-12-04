//! Original cooperative and retained asynchronous continuation storage.

use core::{cell::UnsafeCell, ops::Range};

use crate::metal::processor::treaty::{
    ProcessorId,
    execution::{NativeFrame, NativeSwitch},
};

use super::backend::continuation::{Frame, Saved};

/// Full original asynchronous frame, retained independently of the live Trap.
pub(in crate::metal::processor::execution) struct Suspension {
    processor: ProcessorId,
    span: Range<usize>,
    frame: Frame,
}

impl Suspension {
    pub(in crate::metal::processor::execution) fn new(
        processor: ProcessorId,
        frame: Frame,
        span: Range<usize>,
    ) -> Self {
        Self {
            processor,
            span,
            frame,
        }
    }

    fn valid_for(&self, processor: ProcessorId, span: &Range<usize>) -> bool {
        self.processor == processor && self.span == *span && self.frame.valid_for(span)
    }

    pub(super) unsafe fn resume(&self, dispatcher: &Continuation) {
        unsafe { self.frame.resume(dispatcher.saved.get()) };
    }
}

/// One continuation in the actual linked machine's native save shape.
/// Its consumer owns every access and keeps its stack alive until departure.
pub(crate) struct Continuation {
    saved: UnsafeCell<Saved>,
    suspension: UnsafeCell<Option<Suspension>>,
}

impl Continuation {
    pub(crate) const fn new() -> Self {
        Self {
            saved: UnsafeCell::new(Saved::EMPTY),
            suspension: UnsafeCell::new(None),
        }
    }

    pub(super) unsafe fn switch(&self, incoming: &Self, argument: *const ()) {
        unsafe { Saved::switch(self.saved.get(), incoming.saved.get(), argument) };
    }

    /// # Safety
    /// The caller owns the suspended dispatcher under the current return
    /// relation. No native write may overlap the returned borrow.
    pub(in crate::metal::processor::execution) unsafe fn saved(&self) -> &Saved {
        unsafe { &*self.saved.get() }
    }

    /// Retain the exact interrupted continuation once.
    ///
    /// # Safety
    /// The caller owns the current running Unit's continuation and has
    /// accepted a recoverable return for this exact frame.
    pub(in crate::metal::processor::execution) unsafe fn retain(&self, suspension: Suspension) {
        let stored = unsafe { &mut *self.suspension.get() };
        assert!(stored.is_none());
        *stored = Some(suspension);
    }

    /// # Safety
    /// The caller owns the inactive Unit context.
    pub(super) unsafe fn permits_recovery(
        &self,
        processor: ProcessorId,
        span: &Range<usize>,
    ) -> bool {
        unsafe {
            (*self.suspension.get())
                .as_ref()
                .is_none_or(|saved| saved.valid_for(processor, span))
        }
    }

    /// # Safety
    /// The caller owns the inactive context and has admitted this recovery.
    pub(super) unsafe fn take_suspension(&self) -> Option<Suspension> {
        unsafe { (*self.suspension.get()).take() }
    }
}

impl Continuation {
    /// Requires exclusive use of an inactive context and a live stack extent.
    pub(crate) unsafe fn prepare(&self, stack: usize, entry: extern "C" fn(*const ()) -> !) {
        assert!(stack.is_multiple_of(16));
        unsafe { self.saved.get().write(Saved::initial(stack, entry)) };
    }

    /// Requires an inactive context with no permitted future entry.
    pub(crate) unsafe fn retire(&self) {
        unsafe { self.saved.get().write(Saved::EMPTY) };
        unsafe {
            *self.suspension.get() = None;
        }
    }
}

impl Continuation {
    /// # Safety
    /// The caller owns the inactive Unit context under its admission.
    pub(crate) unsafe fn suspended(&self) -> bool {
        unsafe { (*self.suspension.get()).is_some() }
    }
}
