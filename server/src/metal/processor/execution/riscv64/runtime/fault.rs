//! The live supervisor page-fault frame and its architectural report.
use super::super::continuation::Frame;
use crate::metal::processor::{
    execution::runtime::{PageFault, Return},
    treaty::{PageFaultCause, PageFaultOrigin, PageFaultReport, ProcessorId},
};
use limen_treaty::model::InternalAddress;

pub(super) fn from_scause(cause: usize) -> Option<PageFaultCause> {
    match cause {
        12 => Some(PageFaultCause::Instruction),
        13 => Some(PageFaultCause::Load),
        15 => Some(PageFaultCause::Store),
        _ => None,
    }
}

impl PageFaultReport {
    /// Re-read the original Hart's controls under its admitted installation.
    pub(crate) fn matches_context(
        self,
        native: crate::metal::memory::mmu::treaty::Context,
    ) -> bool {
        use crate::metal::memory::mmu::internal::riscv64::context::Context;

        native.processor() == self.processor.get()
            && native.root().is_some()
            && native.is_current()
            && Context::current().is_some_and(|current| {
                current.bits() == self.satp && current.root() == native.root()
            })
    }
}

impl<'frame> PageFault<'frame> {
    pub(super) fn capture(
        processor: ProcessorId,
        cause: PageFaultCause,
        address: usize,
        satp: u64,
        frame: &'frame mut Frame,
        returning: &'frame mut Option<Return>,
    ) -> Self {
        Self {
            report: PageFaultReport {
                origin: PageFaultOrigin::Supervisor,
                processor,
                cause,
                pc: InternalAddress::new(frame.pc as u64),
                address: InternalAddress::new(address as u64),
                satp,
            },
            frame,
            returning,
            local: core::marker::PhantomData,
        }
    }
}
