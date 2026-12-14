//! The live supervisor page-fault frame and its architectural report.
use crate::model::InternalAddress;
use crate::processor::treaty::{PageFaultCause, PageFaultOrigin, PageFaultReport, ProcessorId};

impl PageFaultReport {
    /// Re-read the original Hart's controls under its admitted installation.
    pub fn matches_context(self, native: crate::memory::mmu::treaty::Context) -> bool {
        use crate::memory::mmu::internal::riscv64::context::Context;

        native.processor() == self.processor.get()
            && native.root().is_some()
            && native.is_current()
            && Context::current().is_some_and(|current| {
                current.bits() == self.satp && current.root() == native.root()
            })
    }

    pub(super) fn supervisor(
        processor: ProcessorId,
        cause: PageFaultCause,
        pc: usize,
        address: usize,
        satp: u64,
    ) -> Self {
        Self {
            origin: PageFaultOrigin::Supervisor,
            processor,
            cause,
            pc: InternalAddress::new(pc as u64),
            address: InternalAddress::new(address as u64),
            satp,
        }
    }
}
