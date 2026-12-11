//! Firmware qualification of the original DMA source and controller.
use super::super::TreeBinding;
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
use core::any::Any;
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

/// The firmware description supplied by the trusted boot path for one PCI input.
pub enum Route<'a, 'fw> {
    DeviceTree(&'a DeviceTree<'fw>, NodeId<'fw>, u16),
    #[cfg(target_arch = "x86_64")]
    Acpi(&'a Acpi<'fw>, u16, u16),
}

impl RequesterControl<NativeController> {
    pub(crate) fn input(&self, route: Route<'_, '_>) -> Result<u32, Error> {
        if let NativeController::Provided(control) = &self.controller {
            return control.0.qualify(route, self.function.physical());
        }
        match route {
            Route::DeviceTree(tree, host, rid) => self.dt_input(tree, host, rid),
            #[cfg(target_arch = "x86_64")]
            Route::Acpi(acpi, segment, rid) => {
                match &self.controller {
                    NativeController::Vtd(c) => vtd_route(acpi, segment, rid, c)?,
                    NativeController::Amdvi(c) => amdvi_route(acpi, segment, rid, c)?,
                    _ => return Err(Error::Scope),
                }
                pci_input(acpi, segment, rid, self.function.physical())
            }
        }
    }
}

/// A controller supplied by the Image from its actual hardware and firmware.
///
/// # Safety
/// A successful qualification must identify the exact input of this retained
/// physical controller. Check the original firmware route, controller scope
/// and PCI function extent. Keep the supplied group and its native effects
/// valid until the requester is reclaimed.
pub unsafe trait RequesterProvider:
    TreeBinding<Binding: 'static, Refresh: 'static, Command: 'static, Error: PartialEq> + 'static
{
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error>;

    fn report(error: Self::Error) -> u32;
}

trait ProviderControl {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<C: RequesterProvider> ProviderControl for C {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error> {
        RequesterProvider::qualify(self, route, function)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

pub struct ProvidedControl(&'static mut dyn ProviderControl);

impl ProvidedControl {
    pub(super) fn get_mut<C: RequesterProvider>(&mut self) -> Option<&mut C> {
        self.0.as_any_mut().downcast_mut::<C>()
    }
}

/// The original typed controller borrowed from its supplied stable storage.
#[must_use]
pub struct Provided<C: RequesterProvider>(&'static mut C);

impl<C: RequesterProvider> Provided<C> {
    pub fn new(controller: &'static mut C) -> Self {
        Self(controller)
    }

    pub fn into_original(self) -> &'static mut C {
        self.0
    }
}

mod sealed {
    pub trait Sealed {}
}

/// Move the original platform control into and out of a prepaid requester slot.
/// Its type determines which installed control may be reclaimed.
pub trait SourceProvider: sealed::Sealed + Sized {
    fn retain(self) -> NativeController;
    fn matches(control: &NativeController) -> bool;
    fn recover(control: NativeController) -> Result<Self, NativeController>;
}

impl<C: RequesterProvider> sealed::Sealed for Provided<C> {}

impl<C: RequesterProvider> SourceProvider for Provided<C> {
    fn retain(self) -> NativeController {
        NativeController::Provided(ProvidedControl(self.0))
    }

    fn matches(control: &NativeController) -> bool {
        matches!(control, NativeController::Provided(control) if control.0.as_any().is::<C>())
    }

    fn recover(control: NativeController) -> Result<Self, NativeController> {
        match control {
            NativeController::Provided(control) if control.0.as_any().is::<C>() => {
                let original = control
                    .0
                    .as_any_mut()
                    .downcast_mut::<C>()
                    .expect("original provider type");
                Ok(Self(original))
            }
            other => Err(other),
        }
    }
}

macro_rules! source_provider {
    ($backend:ident, $variant:ident) => {
        impl sealed::Sealed for $backend::Controller<'static> {}
        impl SourceProvider for $backend::Controller<'static> {
            fn retain(self) -> NativeController {
                NativeController::$variant(self)
            }
            fn matches(control: &NativeController) -> bool {
                matches!(control, NativeController::$variant(_))
            }
            fn recover(control: NativeController) -> Result<Self, NativeController> {
                match control {
                    NativeController::$variant(original) => Ok(original),
                    other => Err(other),
                }
            }
        }
    };
}
source_provider!(iommu, Riscv);
#[cfg(target_arch = "aarch64")]
source_provider!(smmu, Smmu);
#[cfg(target_arch = "x86_64")]
source_provider!(amdvi, Amdvi);
#[cfg(target_arch = "x86_64")]
source_provider!(vtd, Vtd);
