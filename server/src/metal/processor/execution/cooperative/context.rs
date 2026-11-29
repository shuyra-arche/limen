//! Original cooperative and retained asynchronous continuation storage.

use core::{cell::UnsafeCell, ops::Range};

use crate::metal::processor::{execution::runtime::Suspension, treaty::ProcessorId};

use super::native;

/// One continuation in the actual linked machine's native save shape.
/// Its consumer owns every access and keeps its stack alive until departure.
pub(crate) struct Context {
    saved: UnsafeCell<native::Saved>,
    suspension: UnsafeCell<Option<Suspension>>,
}

impl Context {
    pub(crate) const fn new() -> Self {
        Self {
            saved: UnsafeCell::new(native::Saved::EMPTY),
            suspension: UnsafeCell::new(None),
        }
    }

    pub(super) unsafe fn switch(&self, incoming: &Self, argument: *const ()) {
        unsafe { self.switch_to(incoming.saved.get(), argument) };
    }

    /// Save the original outgoing context and enter the supplied native
    /// continuation. The caller owns both live storage relations.
    ///
    /// # Safety
    /// This must be the current exclusively writable outgoing continuation;
    /// incoming and argument remain valid across the native transfer.
    pub(in crate::metal::processor::execution) unsafe fn switch_to(
        &self,
        incoming: *const native::Saved,
        argument: *const (),
    ) {
        unsafe { native::switch(self.saved.get(), incoming, argument) };
    }

    /// # Safety
    /// The caller owns the suspended dispatcher under the current return
    /// relation. No native write may overlap the returned borrow.
    pub(in crate::metal::processor::execution) unsafe fn saved(&self) -> &native::Saved {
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

impl Context {
    /// Requires exclusive use of an inactive context and a live stack extent.
    pub(crate) unsafe fn prepare(&self, stack: usize, entry: extern "C" fn(*const ()) -> !) {
        assert!(stack.is_multiple_of(16));
        unsafe { self.saved.get().write(native::Saved::initial(stack, entry)) };
    }

    /// Requires an inactive context with no permitted future entry.
    pub(crate) unsafe fn retire(&self) {
        unsafe { self.saved.get().write(native::Saved::EMPTY) };
        unsafe {
            *self.suspension.get() = None;
        }
    }
}

impl Context {
    /// # Safety
    /// The caller owns the inactive Unit context under its admission.
    pub(crate) unsafe fn suspended(&self) -> bool {
        unsafe { (*self.suspension.get()).is_some() }
    }
}
