//! Check the captured processor and its original installed translation.

use {
    crate::{
        basis::{
            mapping::{
                DeckId, Error, Qualification,
                recovery::fault::{FaultTarget, access},
            },
            material::table::CellPage,
        },
        cross::custody::internal::range,
        utils::sync::treaty::TurnMode,
    },
    metal::{
        memory::mmu::{internal::Usage, treaty::Privilege},
        processor::treaty::{PageFaultOrigin, PageFaultReport},
    },
};

pub(super) fn target(
    binding: DeckId,
    qualification: &'static Qualification,
    root: &Usage<'_, '_, CellPage>,
    report: PageFaultReport,
    mode: TurnMode,
) -> Result<FaultTarget, Error> {
    let (_, native) = root.installed().ok_or(Error::Shut)?;
    if !report.matches_context(native) {
        return Err(Error::Scope);
    }
    let privilege = match report.origin {
        PageFaultOrigin::Supervisor => Privilege::Kernel,
        PageFaultOrigin::User => Privilege::User,
    };
    binding.fault_target(
        limen_treaty::model::NestAddress::new(report.address.get()),
        access(report.cause),
        qualification,
        privilege,
        |page| {
            if root.admits_span(range(page), mode).map_err(Error::Table)? {
                Ok(())
            } else {
                Err(Error::Scope)
            }
        },
    )
}
