//! The live supervisor page-fault frame and its architectural report.
use super::super::continuation::Frame;
use crate::metal::processor::{
    execution::{continuation::Continuation, runtime::Return},
    treaty::{PageFaultCause, ProcessorId},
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

/// Facts read on this processor before any handler ran. A page fault can
/// denote an absent translation or an access denial in the same address space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageFaultReport {
    pub processor: ProcessorId,
    pub pc: InternalAddress,
    pub address: InternalAddress,
    pub cause: PageFaultCause,
    pub satp: u64,
}

#[must_use]
pub struct PageFault<'frame> {
    report: PageFaultReport,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
    local: core::marker::PhantomData<*mut ()>,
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
    pub fn report(&self) -> PageFaultReport {
        self.report
    }
    pub(in crate::metal::processor::execution) fn retain(
        self,
        span: core::ops::Range<usize>,
        dispatcher: &'static Continuation,
        continuation: &'static Continuation,
    ) -> bool {
        if !span.contains(&self.frame.pc) || self.returning.is_some() {
            return false;
        }
        *self.returning = Some(Return::new(dispatcher, Some(continuation), span));
        true
    }
}
