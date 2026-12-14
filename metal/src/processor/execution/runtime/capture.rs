//! The common live capture and fixed runtime handler relationship.

use core::marker::PhantomData;

use crate::processor::{
    execution::{
        backend::Frame,
        continuation::{Continuation, DispatcherContext, NativeOrigin},
        transfer,
    },
    treaty::{PageFaultReport, ProcessorId},
};

use super::super::backend::runtime::Source;
use super::RuntimeTrap;
use crate::interrupt::treaty::TimerReceipt;
use core::ops::Range;

/// The exact native return selection, constructed only after the owning
/// receiver and execution permission have accepted the original live frame.
struct Return {
    dispatcher: &'static DispatcherContext,
    retain: Option<&'static Continuation>,
}

impl Return {
    fn select(
        slot: &mut Option<Self>,
        frame: &Frame,
        span: &Range<usize>,
        dispatcher: &'static DispatcherContext,
        retain: Option<&'static Continuation>,
    ) -> bool {
        if slot.is_some() || !(transfer::current().valid_for)(frame, span) {
            return false;
        }
        *slot = Some(Self { dispatcher, retain });
        true
    }

    /// # Safety
    /// The original accepted frame still belongs to this processor and this
    /// return relation; the dispatcher is suspended and any retained Unit
    /// continuation is exclusively writable by this capture.
    unsafe fn complete(self, origin: NativeOrigin, processor: ProcessorId, frame: &mut Frame) {
        if let Some(continuation) = self.retain {
            unsafe { continuation.retain_native(origin, processor, frame) };
        }
        unsafe { self.dispatcher.project(frame) };
    }
}

/// The source token belongs to this exact live native capture. No copy
/// of the return slot or frame escapes the bounded handler call.
#[must_use]
pub struct Interrupt<'frame> {
    processor: ProcessorId,
    pub(in crate::processor::execution) source: Source,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
    local: PhantomData<*mut ()>,
}

impl<'frame> Interrupt<'frame> {
    fn new(
        processor: ProcessorId,
        source: Source,
        frame: &'frame mut Frame,
        returning: &'frame mut Option<Return>,
    ) -> Self {
        Self {
            processor,
            source,
            frame,
            returning,
            local: PhantomData,
        }
    }

    pub fn processor(&self) -> ProcessorId {
        self.processor
    }

    pub(in crate::processor::execution) fn select(
        &mut self,
        span: &Range<usize>,
        dispatcher: &'static DispatcherContext,
        retain: Option<&'static Continuation>,
    ) -> bool {
        Return::select(self.returning, self.frame, span, dispatcher, retain)
    }
}

/// Only a timer receipt for this capture can ask to redirect its return.
pub(in crate::processor::execution) fn request_return(
    receipt: &mut TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static DispatcherContext,
    retain: Option<&'static Continuation>,
) -> bool {
    let irq = receipt.interrupt_mut();
    irq.timer_eligible() && irq.select(span, dispatcher, retain)
}

impl RuntimeTrap {
    /// The live frame and its one return slot stay together through the
    /// handler. A declined IRQ returns in place. A fault needs a selection.
    #[inline(always)]
    fn capture(
        &'static self,
        processor: ProcessorId,
        frame: &mut Frame,
        event: impl for<'f> FnOnce(&'f mut Frame, &'f mut Option<Return>) -> Capture<'f>,
    ) -> bool {
        let mut returning = None;
        let capture = event(frame, &mut returning);
        let origin = match &capture {
            Capture::Interrupt(_) => NativeOrigin::Interrupt,
            Capture::PageFault(_) => NativeOrigin::SupervisorFault,
        };
        self.handle(capture);
        let Some(returning) = returning else {
            return false;
        };
        // The adapter admitted the native frame and original local entry.
        unsafe { returning.complete(origin, processor, frame) };
        true
    }

    #[inline(always)]
    pub(in crate::processor::execution) fn deliver(
        &'static self,
        processor: ProcessorId,
        frame: &mut Frame,
        source: Source,
    ) {
        self.capture(processor, frame, |frame, returning| {
            Capture::Interrupt(Interrupt::new(processor, source, frame, returning))
        });
    }

    #[cfg(target_arch = "riscv64")]
    #[inline(always)]
    pub(in crate::processor::execution) fn deliver_page_fault(
        &'static self,
        report: PageFaultReport,
        frame: &mut Frame,
    ) -> bool {
        self.capture(report.processor, frame, |frame, returning| {
            Capture::PageFault(PageFault {
                report,
                frame,
                returning,
                local: PhantomData,
            })
        })
    }
}

/// A native synchronous fault borrowing its original frame and return slot.
#[must_use]
pub struct PageFault<'frame> {
    report: PageFaultReport,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
    local: PhantomData<*mut ()>,
}

impl PageFault<'_> {
    pub fn report(&self) -> PageFaultReport {
        self.report
    }

    pub(in crate::processor::execution) fn retain(
        self,
        span: core::ops::Range<usize>,
        dispatcher: &'static DispatcherContext,
        continuation: &'static Continuation,
    ) -> bool {
        Return::select(
            self.returning,
            self.frame,
            &span,
            dispatcher,
            Some(continuation),
        )
    }
}

/// A captured native event borrowing this layer of the admitted local entry.
pub enum Capture<'frame> {
    Interrupt(Interrupt<'frame>),
    PageFault(PageFault<'frame>),
}

impl<'frame> From<PageFault<'frame>> for Capture<'frame> {
    fn from(fault: PageFault<'frame>) -> Self {
        Self::PageFault(fault)
    }
}

pub trait Handler: Sync {
    fn handle(&self, capture: Capture<'_>);
}

/// A resident handler for the original fixed entry.
/// The native runtime separately owns its admitted sources and legal return.
pub struct Entry {
    handler: &'static dyn Handler,
}

impl Entry {
    pub const fn new(handler: &'static dyn Handler) -> Self {
        Self { handler }
    }

    pub(super) fn handle(&self, capture: Capture<'_>) {
        self.handler.handle(capture);
    }
}
