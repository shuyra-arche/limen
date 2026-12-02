//! Check the captured processor and its original installed translation.

use crate::{
    basis::{
        cell::{Rights, table::CellPage},
        nest::{ContextRef, Error, FaultTarget, cpu_range},
    },
    metal::{
        memory::mmu::internal::{Usage, riscv64::context::Context},
        processor::treaty::{PageFaultCause, PageFaultReport},
        sync::treaty::TurnMode,
    },
};

pub(super) fn target(
    binding: ContextRef,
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
    let rights = match report.cause {
        PageFaultCause::Load => Rights::READ,
        PageFaultCause::Store => Rights::WRITE,
        PageFaultCause::Instruction => Rights::EXECUTE,
    };
    let candidate = binding.locate_fault(report.address.into(), rights)?;
    if !root
        .admits_span(cpu_range(candidate.range()), mode)
        .map_err(Error::Table)?
    {
        return Err(Error::Scope);
    }
    candidate.resolve_route()
}
