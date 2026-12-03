//! Check the captured processor and its original installed translation.

use crate::{
    basis::{
        cell::{Rights, table::CellPage},
        nest::{ContextRef, Error, Qualification, recovery::fault::FaultTarget},
    },
    cross::mapping::internal::range,
    metal::{
        memory::mmu::internal::{Usage, riscv64::context::Context},
        processor::treaty::{PageFaultCause, PageFaultReport},
        sync::treaty::TurnMode,
    },
};

pub(super) fn target(
    binding: ContextRef,
    qualification: &'static Qualification,
    root: &Usage<'_, '_, CellPage>,
    report: PageFaultReport,
    mode: TurnMode,
) -> Result<FaultTarget, Error> {
    let (_, native) = root.installed().ok_or(Error::Shut)?;
    if !native.is_current()
        || native.processor() != report.processor.get()
        || native.root().is_none()
        || Context::current().is_none_or(|r| r.bits() != report.satp || r.root() != native.root())
    {
        return Err(Error::Scope);
    }
    let candidate = binding.locate_fault(report.address.into(), access(report.cause))?;
    if !root
        .admits_span(range(candidate.range()), mode)
        .map_err(Error::Table)?
    {
        return Err(Error::Scope);
    }
    candidate.resolve_route(qualification)
}

pub(super) fn access(cause: PageFaultCause) -> Rights {
    match cause {
        PageFaultCause::Load => Rights::READ,
        PageFaultCause::Store => Rights::WRITE,
        PageFaultCause::Instruction => Rights::EXECUTE,
    }
}
