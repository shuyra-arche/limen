//! Qualify a requester against its actual firmware route and retained controls.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use super::RequesterSlot;
use super::{Error, NativeController, RequesterControl};
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
use crate::metal::{
    memory::mmu::external::iommu,
    platform::description::treaty::devicetree::{DeviceTree, NodeId},
};
#[cfg(target_arch = "x86_64")]
use crate::metal::{
    memory::mmu::external::{amdvi, vtd},
    platform::description::treaty::acpi::Acpi,
};
use limen_treaty::model::PhysicalRange;

pub(super) fn dt_input(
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
    pub(super) fn singleton_input(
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
    pub(super) fn dt_input(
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
#[cfg(target_arch = "aarch64")]
impl RequesterSlot {
    /// # Safety
    /// Own the complete physical isolation group, its firmware route, clocks
    /// and drain path under the same exclusivity contract as `admit`.
    pub unsafe fn admit_smmu(
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        rid: u16,
        control: RequesterControl<smmu::Controller<'static>>,
    ) -> Result<Self, (RequesterControl<smmu::Controller<'static>>, Error)> {
        let input = dt_input(
            tree,
            host,
            rid,
            control.function.physical(),
            control.controller.registers(),
            |n| smmu::registers(n).ok().flatten(),
        );
        Self::admit_input(input, control, NativeController::Smmu)
    }
    pub fn reclaim_smmu(&self) -> Result<RequesterControl<smmu::Controller<'static>>, Error> {
        self.reclaim_native(
            |c| matches!(c, NativeController::Smmu(_)),
            |c| match c {
                NativeController::Smmu(c) => c,
                _ => unreachable!(),
            },
        )
    }
}

#[cfg(target_arch = "x86_64")]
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

#[cfg(target_arch = "x86_64")]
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

#[cfg(target_arch = "x86_64")]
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

#[cfg(target_arch = "x86_64")]
macro_rules! acpi_requester {
    ($admit:ident,$recheck:ident,$reclaim:ident,$backend:ident,$kind:ident,$route:ident) => {
        impl RequesterSlot {
            /// # Safety
            /// Control all original PCI inputs in this unaliased group.
            /// Freeze topology, exclude peer paths, ATS and other issuers, and
            /// retain the original gates and independent completion path.
            pub unsafe fn $admit(
                acpi: &Acpi<'_>,
                segment: u16,
                rid: u16,
                control: RequesterControl<$backend::Controller<'static>>,
            ) -> Result<Self, (RequesterControl<$backend::Controller<'static>>, Error)> {
                let input = $route(acpi, segment, rid, &control.controller)
                    .and_then(|()| pci_input(acpi, segment, rid, control.function.physical()));
                Self::admit_input(input, control, NativeController::$kind)
            }

            pub fn $recheck(&self, acpi: &Acpi<'_>, segment: u16, rid: u16) -> Result<(), Error> {
                let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
                let local = inner.as_mut().ok_or(Error::Gone)?;
                if !local.qualified {
                    return Err(Error::Shut);
                }
                let valid = matches!(&local.control.controller,
                    NativeController::$kind(controller)
                        if $route(acpi, segment, rid, controller).is_ok()
                            && pci_input(acpi, segment, rid, local.control.function.physical())
                                == Ok(local.input)
                );
                if valid {
                    return Ok(());
                }
                local.withdraw_qualification();
                Err(Error::Scope)
            }

            pub fn $reclaim(&self) -> Result<RequesterControl<$backend::Controller<'static>>, Error> {
                self.reclaim_native(
                    |controller| matches!(controller, NativeController::$kind(_)),
                    |controller| match controller {
                        NativeController::$kind(value) => value,
                        _ => unreachable!("validated native controller"),
                    },
                )
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
acpi_requester!(admit_vtd, recheck_vtd, reclaim_vtd, vtd, Vtd, vtd_route);
#[cfg(target_arch = "x86_64")]
acpi_requester!(
    admit_amdvi,
    recheck_amdvi,
    reclaim_amdvi,
    amdvi,
    Amdvi,
    amdvi_route
);
