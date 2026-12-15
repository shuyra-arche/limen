//! Original native IRQ capture and exact return.

use crate::processor::execution::continuation::DispatcherContext;
use core::ops::Range;

use crate::{
    interrupt::treaty::reception::supervisor::{self, Cause},
    processor::{execution::runtime::Interrupt, executor::local, treaty::PageFaultReport},
};

use super::super::{Frame, execution};

pub(in crate::processor::execution) type Source = Cause;
impl Interrupt<'_> {
    /// Observe the original supervisor cause; this grants no reception right.
    pub fn cause(&self) -> Cause {
        self.source
    }

    /// Check this capture against the actual interrupt entry before opening scratch state.
    pub fn is_current(&self) -> bool {
        local::interrupt_local().is_some_and(|(processor, _)| processor == self.processor())
    }
}

impl Interrupt<'_> {
    pub(in crate::processor::execution) fn timer_eligible(&self) -> bool {
        self.cause() == Cause::Timer
    }
}
/// Only the software-line receiver can acknowledge the original capture.
/// The dispatcher independently verifies the exact running occupancy.
pub(in crate::processor::execution) fn request_ipi_return(
    mut interrupt: Interrupt<'_>,
    span: &Range<usize>,
    dispatcher: &'static DispatcherContext,
) -> bool {
    interrupt.cause() == Cause::Software && interrupt.select(span, dispatcher, None)
}

pub(super) extern "C" fn dispatch(frame: &mut Frame, cause: usize) -> bool {
    let Some(pc) = (execution().transfer.instruction)(frame) else {
        return false;
    };
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    if let Some(fault) = (super::super::execution().page_fault)(cause) {
        let (address, satp) = unsafe { (execution().fault)() };
        let report = PageFaultReport::supervisor(processor, fault, pc, address, satp);
        return runtime.deliver_page_fault(report, frame);
    }
    let cause = match supervisor::decode(cause) {
        Some(Cause::Software) if runtime.material.sources.software() => Cause::Software,
        Some(Cause::Timer) if runtime.material.sources.timer() => Cause::Timer,
        Some(Cause::External) if runtime.material.sources.external() => Cause::External,
        _ => return false,
    };
    runtime.deliver(processor, frame, cause);
    true
}
