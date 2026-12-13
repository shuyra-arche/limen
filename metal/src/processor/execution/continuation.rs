//! Original cooperative and retained asynchronous continuation storage.

use core::{cell::UnsafeCell, ops::Range};

use crate::processor::treaty::{
    ProcessorId,
    execution::{NativeFrame, NativeSwitch},
};

use super::backend::continuation::{Frame, Saved};

#[cfg(target_arch = "riscv64")]
use crate::processor::treaty::PageFaultReport;

/// Full original asynchronous frame, retained independently of the live Trap.
pub(in crate::processor::execution) struct Suspension {
    processor: ProcessorId,
    frame: Frame,
}

impl Suspension {
    pub(in crate::processor::execution) fn new(processor: ProcessorId, frame: Frame) -> Self {
        Self { processor, frame }
    }

    fn valid_for(&self, processor: ProcessorId, span: &Range<usize>) -> bool {
        self.processor == processor && self.frame.valid_for(span)
    }

    pub(super) unsafe fn resume(&self, dispatcher: &Continuation) {
        unsafe { self.frame.resume(dispatcher.saved.get()) };
    }
}

/// One continuation in the actual linked machine's native save shape.
/// Its consumer owns every access and keeps its stack alive until departure.
pub struct Continuation {
    saved: UnsafeCell<Saved>,
    suspension: UnsafeCell<Option<Held>>,
}

enum Held {
    Native(Suspension),
    // The actual captured User frame remains on the supervisor stack.
    #[cfg(target_arch = "riscv64")]
    User(PageFaultReport),
}

impl Continuation {
    pub const fn new() -> Self {
        Self {
            saved: UnsafeCell::new(<Saved as NativeSwitch>::EMPTY),
            suspension: UnsafeCell::new(None),
        }
    }

    pub(super) unsafe fn switch(&self, incoming: &Self, argument: *const ()) {
        unsafe { Saved::switch(self.saved.get(), incoming.saved.get(), argument) };
    }

    /// # Safety
    /// The caller owns the suspended dispatcher under the current return
    /// relation. No native write may overlap the returned borrow.
    pub(in crate::processor::execution) unsafe fn saved(&self) -> &Saved {
        unsafe { &*self.saved.get() }
    }

    /// Retain the exact interrupted continuation once.
    ///
    /// # Safety
    /// The caller owns the current running Unit's continuation and has
    /// accepted a recoverable return for this exact frame.
    pub(in crate::processor::execution) unsafe fn retain(&self, suspension: Suspension) {
        let stored = unsafe { &mut *self.suspension.get() };
        assert!(stored.is_none());
        *stored = Some(Held::Native(suspension));
    }

    /// The genuine User capture is retained by the caller on this stack.
    #[cfg(target_arch = "riscv64")]
    pub(super) unsafe fn retain_user_fault(&self, report: PageFaultReport) {
        let stored = unsafe { &mut *self.suspension.get() };
        assert!(stored.is_none());
        *stored = Some(Held::User(report));
    }

    /// The caller owns the inactive continuation under its original admission.
    #[cfg(target_arch = "riscv64")]
    pub(super) unsafe fn holds_user_fault(&self, report: PageFaultReport) -> bool {
        matches!(
            unsafe { &*self.suspension.get() },
            Some(Held::User(original)) if *original == report
        )
    }

    /// Clear only this exact admitted cooperative recovery.
    #[cfg(target_arch = "riscv64")]
    pub(super) unsafe fn release_user_fault(&self, report: PageFaultReport) {
        assert!(unsafe { self.holds_user_fault(report) });
        unsafe { self.suspension.get().write(None) };
    }

    /// # Safety
    /// The caller owns the inactive Unit context.
    pub(super) unsafe fn permits_recovery(
        &self,
        processor: ProcessorId,
        span: &Range<usize>,
    ) -> bool {
        match unsafe { &*self.suspension.get() } {
            None => true,
            Some(Held::Native(saved)) => saved.valid_for(processor, span),
            #[cfg(target_arch = "riscv64")]
            Some(Held::User(_)) => false,
        }
    }

    /// # Safety
    /// The caller owns the inactive context and has admitted this recovery.
    pub(super) unsafe fn take_suspension(&self) -> Option<Suspension> {
        let stored = unsafe { &mut *self.suspension.get() };
        if !matches!(stored, Some(Held::Native(_))) {
            return None;
        }
        match stored.take() {
            Some(Held::Native(native)) => Some(native),
            _ => unreachable!("original native frame"),
        }
    }
}

impl Continuation {
    /// Requires exclusive use of an inactive context and a live stack extent.
    pub unsafe fn prepare(&self, stack: usize, entry: extern "C" fn(*const ()) -> !) {
        assert!(stack.is_multiple_of(16));
        unsafe { self.saved.get().write(Saved::initial(stack, entry)) };
    }

    /// Requires an inactive context with no permitted future entry.
    pub unsafe fn retire(&self) {
        unsafe { self.saved.get().write(<Saved as NativeSwitch>::EMPTY) };
        unsafe {
            *self.suspension.get() = None;
        }
    }
}

impl Continuation {
    /// # Safety
    /// The caller owns the inactive Unit context under its admission.
    pub unsafe fn suspended(&self) -> bool {
        unsafe { (*self.suspension.get()).is_some() }
    }
}

impl Continuation {
    /// # Safety
    /// Same exclusive storage, live stack and entry requirements as prepare.
    pub unsafe fn try_prepare(&self, stack: usize, entry: extern "C" fn(*const ()) -> !) -> bool {
        unsafe { self.prepare(stack, entry) };
        true
    }
}
