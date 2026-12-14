//! Original cooperative and retained asynchronous continuation storage.

use core::{cell::UnsafeCell, ops::Range};

use super::{
    backend::{Frame, Saved},
    transfer,
};
use crate::processor::treaty::{PageFaultOrigin, PageFaultReport, ProcessorId};

/// Full original asynchronous frame, retained independently of the live Trap.
pub(super) struct Suspension {
    processor: ProcessorId,
    frame: Frame,
}

impl Suspension {
    fn valid_for(&self, processor: ProcessorId, span: &Range<usize>) -> bool {
        self.processor == processor && (transfer::current().valid_for)(&self.frame, span)
    }

    pub(super) fn frame(&self) -> &Frame {
        &self.frame
    }
}

/// One continuation in the actual linked machine's native save shape.
/// Its consumer owns every access and keeps its stack alive until departure.
pub struct Continuation {
    pub(super) saved: UnsafeCell<Saved>,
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
            saved: UnsafeCell::new(Saved::EMPTY),
            suspension: UnsafeCell::new(None),
        }
    }

    // Both recovery forms occupy the same Unit. Neither can replace the other.
    unsafe fn hold(&self, original: Held) {
        let stored = unsafe { &mut *self.suspension.get() };
        assert!(stored.is_none());
        *stored = Some(original);
    }

    /// Retain the exact interrupted continuation before dispatcher projection.
    ///
    /// # Safety
    /// The caller owns the current running Unit's continuation and has
    /// accepted a recoverable return for this exact frame.
    pub(super) unsafe fn retain_native(&self, processor: ProcessorId, frame: &Frame) {
        unsafe {
            self.hold(Held::Native(Suspension {
                processor,
                frame: *frame,
            }))
        };
    }

    /// The genuine User capture is retained by the caller on this stack.
    #[cfg(target_arch = "riscv64")]
    pub(super) unsafe fn retain_user_fault(&self, report: PageFaultReport) {
        unsafe { self.hold(Held::User(report)) };
    }

    /// The caller owns the inactive continuation under its original admission.
    #[cfg(target_arch = "riscv64")]
    unsafe fn holds_user_fault(&self, report: PageFaultReport) -> bool {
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

    /// A fault needs an actual retained original. An empty cooperative
    /// continuation is eligible for ordinary entry only.
    ///
    /// # Safety
    /// The caller owns the inactive Unit under the original installation.
    pub(super) unsafe fn permits_fault_resume(&self, report: PageFaultReport) -> bool {
        match report.origin {
            PageFaultOrigin::Supervisor => {
                let Some(Held::Native(saved)) = (unsafe { &*self.suspension.get() }) else {
                    return false;
                };
                let pc = report.pc.get() as usize;
                pc.checked_add(1)
                    .is_some_and(|end| saved.valid_for(report.processor, &(pc..end)))
            }
            #[cfg(target_arch = "riscv64")]
            PageFaultOrigin::User => unsafe { self.holds_user_fault(report) },
            #[cfg(not(target_arch = "riscv64"))]
            PageFaultOrigin::User => false,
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

    /// Requires exclusive use of an inactive context and a live stack extent.
    pub unsafe fn prepare(&self, stack: usize, entry: extern "C" fn(*const ()) -> !) {
        assert!(stack.is_multiple_of(16));
        unsafe {
            self.saved
                .get()
                .write((transfer::current().initial)(stack, entry))
        };
    }

    /// Requires an inactive context with no permitted future entry.
    pub unsafe fn retire(&self) {
        unsafe { self.saved.get().write(Saved::EMPTY) };
        unsafe {
            *self.suspension.get() = None;
        }
    }

    /// # Safety
    /// The caller owns the inactive Unit context under its admission.
    pub unsafe fn suspended(&self) -> bool {
        unsafe { (*self.suspension.get()).is_some() }
    }

    /// # Safety
    /// Same exclusive storage, live stack and entry requirements as prepare.
    pub unsafe fn try_prepare(&self, stack: usize, entry: extern "C" fn(*const ()) -> !) -> bool {
        unsafe { self.prepare(stack, entry) };
        true
    }
}
