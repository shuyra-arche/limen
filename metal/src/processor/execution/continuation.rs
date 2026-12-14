//! The dispatcher and Unit share an ordinary ABI. Only the Unit can retain
//! a complete capture and select it for a subsequent switch.

use core::{cell::UnsafeCell, ops::Range};

use super::{
    backend::{Frame, Saved},
    transfer,
};
use crate::processor::treaty::{PageFaultOrigin, PageFaultReport, ProcessorId};

/// A matching PC and processor alone cannot distinguish a timer return
/// from a synchronous retry. Keep the live event's origin with its frame.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum NativeOrigin {
    Interrupt,
    SupervisorFault,
}

/// Full original native frame, retained independently of the live Trap.
struct Suspension {
    processor: ProcessorId,
    frame: Frame,
}

impl Suspension {
    fn valid_for(&self, processor: ProcessorId, span: &Range<usize>) -> bool {
        self.processor == processor && (transfer::current().valid_for)(&self.frame, span)
    }
}

/// One continuation in the actual linked machine's native save shape.
/// Its consumer owns every access and keeps its stack alive until departure.
pub struct Continuation {
    saved: UnsafeCell<Saved>,
    suspension: UnsafeCell<Option<Held>>,
}

enum Held {
    Native(NativeOrigin, Suspension),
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

    // The Unit holds one original. No recovery path can replace another.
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
    pub(super) unsafe fn retain_native(
        &self,
        origin: NativeOrigin,
        processor: ProcessorId,
        frame: &Frame,
    ) {
        unsafe {
            self.hold(Held::Native(
                origin,
                Suspension {
                    processor,
                    frame: *frame,
                },
            ))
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

    /// # Safety
    /// The caller owns the inactive Unit context.
    pub(super) unsafe fn permits_recovery(
        &self,
        processor: ProcessorId,
        span: &Range<usize>,
    ) -> bool {
        match unsafe { &*self.suspension.get() } {
            None => true,
            Some(Held::Native(NativeOrigin::Interrupt, saved)) => saved.valid_for(processor, span),
            Some(Held::Native(NativeOrigin::SupervisorFault, _)) => false,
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
                let Some(Held::Native(NativeOrigin::SupervisorFault, saved)) =
                    (unsafe { &*self.suspension.get() })
                else {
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
    /// The caller owns the inactive Unit and has admitted an ordinary switch.
    pub(super) unsafe fn cooperative(&self, argument: *const ()) -> Incoming<'_> {
        assert!(!unsafe { self.suspended() });
        Incoming(Target::Cooperative(&self.saved, argument))
    }

    /// # Safety
    /// The caller owns the inactive Unit and has admitted this recovery.
    /// Keep the original frame on the dispatcher's stack for the entire
    /// transfer. Only an empty slot permits a fresh cooperative entry.
    pub(super) unsafe fn with_recovery(
        &self,
        argument: *const (),
        enter: impl FnOnce(Incoming<'_>),
    ) {
        if !unsafe { self.suspended() } {
            enter(Incoming(Target::Cooperative(&self.saved, argument)));
            return;
        }
        let frame = unsafe { self.take_native(NativeOrigin::Interrupt) };
        enter(Incoming(Target::Native(&frame)));
    }

    /// # Safety
    /// The original owner has checked the report, processor and installation.
    /// Only the exact User report releases the supervisor's cooperative save.
    /// A supervisor fault always retries the native instruction.
    pub(super) unsafe fn with_fault(
        &self,
        report: PageFaultReport,
        enter: impl FnOnce(Incoming<'_>, Option<Range<usize>>),
    ) {
        #[cfg(target_arch = "riscv64")]
        if report.origin == PageFaultOrigin::User {
            assert!(unsafe { self.holds_user_fault(report) });
            unsafe { self.suspension.get().write(None) };
            enter(
                Incoming(Target::Cooperative(&self.saved, core::ptr::null())),
                None,
            );
            return;
        }
        let frame = unsafe { self.take_native(NativeOrigin::SupervisorFault) };
        let pc = report.pc.get() as usize;
        enter(Incoming(Target::Native(&frame)), Some(pc..pc + 1));
    }

    // Check the origin before clearing the slot. No borrow of
    // the slot may survive re-entry: the next IRQ can fill it immediately.
    unsafe fn take_native(&self, expected: NativeOrigin) -> Frame {
        let stored = unsafe { &mut *self.suspension.get() };
        let Some(Held::Native(origin, original)) = stored.as_ref() else {
            unreachable!("recovery requires the admitted native frame");
        };
        assert!(*origin == expected);
        let frame = original.frame;
        *stored = None;
        frame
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

/// One admitted transfer. Only ordinary entry supplies an argument. A
/// native return borrows all registers from the retained original instead.
#[must_use]
pub(super) struct Incoming<'a>(Target<'a>);

enum Target<'a> {
    Cooperative(&'a UnsafeCell<Saved>, *const ()),
    Native(&'a Frame),
}

/// The resident dispatcher is always suspended at an ordinary ABI call.
#[repr(transparent)]
pub(super) struct DispatcherContext(UnsafeCell<Saved>);

impl DispatcherContext {
    pub(super) const fn new() -> Self {
        Self(UnsafeCell::new(Saved::EMPTY))
    }

    /// The original dispatcher owns both stacks and the admitted entry.
    pub(super) unsafe fn enter(&self, entry: Incoming<'_>) {
        match entry.0 {
            Target::Cooperative(saved, argument) => unsafe {
                (transfer::current().switch)(self.0.get(), saved.get(), argument)
            },
            Target::Native(frame) => unsafe { (transfer::current().resume)(frame, self.0.get()) },
        }
    }

    /// The running Unit leaves to its own suspended dispatcher.
    pub(super) unsafe fn leave(&self, unit: &Continuation) {
        unsafe { (transfer::current().switch)(unit.saved.get(), self.0.get(), core::ptr::null()) }
    }

    /// Only after the original capture has been retained or legally discarded.
    /// The suspended ABI area cannot be written during this projection.
    pub(super) unsafe fn project(&self, frame: &mut Frame) {
        unsafe { (transfer::current().project)(frame, &*self.0.get()) }
    }
}
