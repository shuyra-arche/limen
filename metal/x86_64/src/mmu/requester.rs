use super::{amdvi, vtd};
use metal::{
    description::treaty::acpi::Acpi,
    memory::mmu::external::usage::{
        Error,
        controller::source::{RequesterProvider, Route},
    },
    model::PhysicalRange,
};
fn vtd_route(
    acpi: &Acpi<'_>,
    segment: u16,
    rid: u16,
    ctrl: &vtd::Controller<'_>,
) -> Result<(), Error> {
    let dmar = acpi.dmar().map_err(|_| Error::Scope)?.ok_or(Error::Scope)?;
    if dmar.has_reserved_memory() {
        return Err(Error::Scope);
    }
    let mut units = dmar.units();
    let unit = units.next().ok_or(Error::Scope)?;
    let original = ctrl.unit();
    if units.next().is_some()
        || unit.segment() != segment
        || unit.registers() != original.registers()
        || unit.segment() != original.segment()
        || unit.host_address_bits() != original.host_address_bits()
        || unit.device_scopes() != original.device_scopes()
        || unit.includes_all_pci() != original.includes_all_pci()
        || !(unit.includes_all_pci()
            || unit.lists_root_endpoint((rid >> 8) as u8, (rid >> 3 & 31) as u8, (rid & 7) as u8))
    {
        return Err(Error::Scope);
    }
    Ok(())
}

fn amdvi_route(
    acpi: &Acpi<'_>,
    segment: u16,
    rid: u16,
    ctrl: &amdvi::Controller<'_>,
) -> Result<(), Error> {
    let unit = acpi.ivhd().map_err(|_| Error::Scope)?.ok_or(Error::Scope)?;
    if unit.segment() != segment || !unit.selects(rid) || !ctrl.matches(unit) {
        return Err(Error::Scope);
    }
    Ok(())
}

fn pci_input(
    acpi: &Acpi<'_>,
    segment: u16,
    rid: u16,
    physical: PhysicalRange,
) -> Result<u32, Error> {
    if acpi
        .pci_ecam_function(segment, rid)
        .map_err(|_| Error::Scope)?
        != Some(physical)
    {
        return Err(Error::Scope);
    }
    Ok(u32::from(rid))
}

// The retained unit and its original requester must both match the firmware route.
unsafe impl RequesterProvider for vtd::Controller<'static> {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error> {
        let Route::Acpi(acpi, segment, rid) = route else {
            return Err(Error::Scope);
        };
        vtd_route(acpi, segment, rid, self)?;
        pci_input(acpi, segment, rid, function)
    }
    fn report(error: Self::Error) -> u32 {
        error as u32
    }
}
// The retained unit and its original requester must both match the firmware route.
unsafe impl RequesterProvider for amdvi::Controller<'static> {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error> {
        let Route::Acpi(acpi, segment, rid) = route else {
            return Err(Error::Scope);
        };
        amdvi_route(acpi, segment, rid, self)?;
        pci_input(acpi, segment, rid, function)
    }
    fn report(error: Self::Error) -> u32 {
        error as u32
    }
}
