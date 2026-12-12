//! Check the captured processor and its original installed translation.

use {
    crate::{
        basis::{
            cell::{Rights, table::CellPage},
            nest::{DeckLocator, Error, Qualification, recovery::fault::FaultTarget},
        },
        cross::custody::internal::range,
        utils::sync::treaty::TurnMode,
    },
    metal::{
        memory::mmu::{internal::Usage, treaty::Privilege},
        processor::treaty::{PageFaultCause, PageFaultOrigin, PageFaultReport},
    },
};

pub(super) fn target(
    binding: DeckLocator,
    qualification: &'static Qualification,
    root: &Usage<'_, '_, CellPage>,
    report: PageFaultReport,
    mode: TurnMode,
) -> Result<FaultTarget, Error> {
    let (_, native) = root.installed().ok_or(Error::Shut)?;
    if !report.matches_context(native) {
        return Err(Error::Scope);
    }
    let candidate = binding.locate_fault(
        limen_treaty::model::NestAddress::new(report.address.get()),
        access(report.cause),
    )?;
    if !root
        .admits_span(range(candidate.range()), mode)
        .map_err(Error::Table)?
    {
        return Err(Error::Scope);
    }
    let privilege = match report.origin {
        PageFaultOrigin::Supervisor => Privilege::Kernel,
        PageFaultOrigin::User => Privilege::User,
    };
    candidate.resolve_route(qualification, privilege)
}

pub(super) fn access(cause: PageFaultCause) -> Rights {
    match cause {
        PageFaultCause::Load => Rights::READ,
        PageFaultCause::Store => Rights::WRITE,
        PageFaultCause::Instruction => Rights::EXECUTE,
    }
}
