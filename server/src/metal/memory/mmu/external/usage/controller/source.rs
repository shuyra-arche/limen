//! Firmware qualification of the original DMA source and controller.
use super::{Controller as NativeController, Error};
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
use crate::metal::{
    memory::mmu::external::iommu,
    platform::{
        description::treaty::devicetree::{DeviceTree, NodeId},
        pci::EcamBusMaster,
    },
};
#[cfg(target_arch = "x86_64")]
use crate::metal::{
    memory::mmu::external::{amdvi, vtd},
    platform::description::treaty::acpi::Acpi,
};
use limen_treaty::model::PhysicalRange;

/// The source owner retains both independent controls. The first supported
/// profile dedicates this controller to the slot until it is reclaimed.
pub struct RequesterControl<C = iommu::Controller<'static>> {
    pub controller: C,
    pub function: EcamBusMaster<'static>,
}

pub(crate) fn dt_input(
    tree: &DeviceTree<'_>,
    host: NodeId<'_>,
    requester: u16,
    ecam: PhysicalRange,
    registers: PhysicalRange,
    describe: impl FnOnce(
        crate::metal::platform::description::treaty::devicetree::Node<'_, '_>,
    ) -> Option<PhysicalRange>,
) -> Result<u32, Error> {
    let host = tree.node(host).ok_or(Error::Scope)?;
    let route = host
        .pci_singleton_iommu_route(requester)
        .map_err(|_| Error::Scope)?
        .ok_or(Error::Scope)?;
    let cfg = host
        .pci_ecam_function(requester)
        .map_err(|_| Error::Scope)?;
    let native = tree
        .node(route.controller)
        .and_then(describe)
        .ok_or(Error::Scope)?;
    if ecam != cfg || native != registers {
        return Err(Error::Scope);
    }
    Ok(route.input)
}
impl RequesterControl {
    pub(crate) fn singleton_input(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        rid: u16,
    ) -> Result<u32, Error> {
        dt_input(
            tree,
            host,
            rid,
            self.function.physical(),
            self.controller.registers(),
            |n| iommu::registers(n).ok().flatten(),
        )
    }
}
impl RequesterControl<NativeController> {
    pub(crate) fn dt_input(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        rid: u16,
    ) -> Result<u32, Error> {
        match &self.controller {
            NativeController::Riscv(c) => dt_input(
                tree,
                host,
                rid,
                self.function.physical(),
                c.registers(),
                |n| iommu::registers(n).ok().flatten(),
            ),
            #[cfg(target_arch = "aarch64")]
            NativeController::Smmu(c) => dt_input(
                tree,
                host,
                rid,
                self.function.physical(),
                c.registers(),
                |n| smmu::registers(n).ok().flatten(),
            ),
            #[cfg(target_arch = "x86_64")]
            _ => Err(Error::Scope),
        }
    }
}
impl RequesterControl<NativeController> {
    pub(crate) fn rv_route(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        rid: u16,
        function: &EcamBusMaster<'_>,
    ) -> Result<u32, Error> {
        match &self.controller {
            NativeController::Riscv(controller) => dt_input(
                tree,
                host,
                rid,
                function.physical(),
                controller.registers(),
                |node| iommu::registers(node).ok().flatten(),
            ),
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn vtd_route(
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

#[cfg(target_arch = "x86_64")]
pub(crate) fn amdvi_route(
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

#[cfg(target_arch = "x86_64")]
pub(crate) fn pci_input(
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
