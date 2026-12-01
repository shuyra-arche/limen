//! Qualify a requester against its actual firmware route and retained controls.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use super::RequesterSlot;
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use super::{Error, NativeController, RequesterControl};
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
#[cfg(target_arch = "x86_64")]
use crate::metal::memory::mmu::treaty::device::source::{amdvi_route, pci_input, vtd_route};
#[cfg(target_arch = "x86_64")]
use crate::metal::{
    memory::mmu::external::{amdvi, vtd},
    platform::description::treaty::acpi::Acpi,
};
#[cfg(target_arch = "aarch64")]
use crate::metal::{
    memory::mmu::treaty::device::source::dt_input,
    platform::description::treaty::devicetree::{DeviceTree, NodeId},
};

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
                if local.qualification == super::Qualification::Closing {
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
