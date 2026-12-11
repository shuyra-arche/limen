//! Original native IRQ capture and exact return.

use core::ops::Range;

use crate::metal::{
    interrupt::{riscv64::internal::supervisor::Cause, treaty::TimerReceipt},
    processor::{
        description::riscv64::status::Status,
        execution::{
            continuation::Continuation,
            runtime::{Capture, Interrupt, PageFault, Return},
        },
        executor::local,
    },
};

use super::super::{continuation::Frame, execution, extension::Segment, profile};

const INTERRUPT: usize = 1 << (usize::BITS - 1);
const SOFTWARE_CAUSE: usize = INTERRUPT | 1;
const TIMER_CAUSE: usize = INTERRUPT | 5;
pub(super) const EXTERNAL_CAUSE: usize = INTERRUPT | 9;

/// The original live supervisor frame, cause and local return position.
pub(in crate::metal::processor::execution) struct Native<'frame> {
    cause: Cause,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

impl Interrupt<'_> {
    /// Observe the original supervisor cause; this grants no reception right.
    pub fn cause(&self) -> Cause {
        self._native.cause
    }

    /// Run an independent native scratch segment within this live handler.
    ///
    /// # Safety
    /// The eager segment belongs exclusively to this handler. Its complete
    /// scratch image and calls fit the remaining IRQ stack. The body keeps
    /// interrupts masked and does not pause, fault, or unwind.
    pub unsafe fn run_segment(&mut self, segment: &mut Segment<'_>) -> Option<usize> {
        let (processor, _) = local::interrupt_local()?;
        if processor != self.processor() {
            return None;
        }
        unsafe { segment.run_interrupt(processor) }
    }
}

/// Consume the accepted capture to request one native return redirection.
/// The original occupancy and stop permission are checked by Execution.
pub(in crate::metal::processor) fn request_return(
    receipt: &mut TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    let interrupt = receipt.interrupt_mut();
    interrupt.cause() == Cause::Timer && select_return(interrupt, span, dispatcher, retain)
}

/// Only the software-line receiver can acknowledge the original capture.
/// The dispatcher independently verifies the exact running occupancy.
pub(in crate::metal::processor::execution) fn request_ipi_return(
    mut interrupt: Interrupt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
) -> bool {
    interrupt.cause() == Cause::Software && select_return(&mut interrupt, span, dispatcher, None)
}

fn select_return(
    interrupt: &mut Interrupt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    if !span.contains(&interrupt._native.frame.pc) || interrupt._native.returning.is_some() {
        return false;
    }
    *interrupt._native.returning = Some(Return::new(dispatcher, retain));
    true
}

pub(super) extern "C" fn dispatch(frame: &mut Frame, cause: usize) -> bool {
    let status = Status::from_bits(frame.status);
    if !status.previous_supervisor() || !profile::integer(status) {
        return false;
    }
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    let mut returning = None;
    if let Some(fault) = super::fault::from_scause(cause) {
        let (address, satp) = unsafe { (execution().fault)() };
        runtime.handle(
            PageFault::capture(processor, fault, address, satp, frame, &mut returning).into(),
        );
        let Some(returning) = returning else {
            return false;
        };
        unsafe { returning.complete(processor, frame) };
        return true;
    }
    let cause = match cause {
        SOFTWARE_CAUSE if runtime.material.sources.software() => Cause::Software,
        TIMER_CAUSE if runtime.material.sources.timer() => Cause::Timer,
        EXTERNAL_CAUSE if runtime.material.sources.external() => Cause::External,
        _ => return false,
    };
    let native = Native {
        cause,
        frame,
        returning: &mut returning,
    };
    runtime.handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(returning) = returning {
        unsafe { returning.complete(processor, frame) };
    }
    true
}
