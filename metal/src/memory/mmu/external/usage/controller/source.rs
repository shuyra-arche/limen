//! Firmware qualification of the original DMA source and controller.
use super::super::TreeBinding;
use super::{Controller as NativeController, Error};
#[cfg(target_arch = "x86_64")]
use crate::description::treaty::acpi::Acpi;
use crate::model::PhysicalRange;
use crate::{
    description::treaty::devicetree::{DeviceTree, NodeId},
    pci::EcamBusMaster,
};
use core::any::Any;

/// The source owner retains both independent controls. The first supported
/// profile dedicates this controller to the slot until it is reclaimed.
pub struct RequesterControl<C> {
    pub controller: C,
    pub function: EcamBusMaster<'static>,
}

pub fn dt_input(
    tree: &DeviceTree<'_>,
    host: NodeId<'_>,
    requester: u16,
    ecam: PhysicalRange,
    registers: PhysicalRange,
    describe: impl FnOnce(crate::description::treaty::devicetree::Node<'_, '_>) -> Option<PhysicalRange>,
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
/// The firmware description supplied by the trusted boot path for one PCI input.
pub enum Route<'a, 'fw> {
    DeviceTree(&'a DeviceTree<'fw>, NodeId<'fw>, u16),
    #[cfg(target_arch = "x86_64")]
    Acpi(&'a Acpi<'fw>, u16, u16),
}

impl RequesterControl<NativeController> {
    pub fn input(&self, route: Route<'_, '_>) -> Result<u32, Error> {
        self.controller.0.qualify(route, self.function.physical())
    }

    pub fn peer_route(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        rid: u16,
        function: &EcamBusMaster<'_>,
    ) -> Result<u32, Error> {
        self.controller
            .0
            .qualify(Route::DeviceTree(tree, host, rid), function.physical())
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

    /// Paired sources require preflight of both positions on the original unit.
    /// The default admits no additional member.
    fn check_pair(
        &self,
        _first: u32,
        _second: u32,
        _root: crate::model::PhysicalAddress,
        _tag: u32,
    ) -> Result<(), Error> {
        Err(Error::Scope)
    }

    /// Describe an actual retained binding without granting command authority.
    fn describe(_binding: Self::Binding) -> Option<super::peer::Binding> {
        None
    }

    /// Preserve the actual primary context when adding a second input.
    fn peer_context(_binding: Self::Binding, _input: u32) -> Result<Self::Context, Self::Error> {
        Err(Self::stale())
    }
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
    pub(super) fn get<C: RequesterProvider>(&self) -> Option<&C> {
        self.0.as_any().downcast_ref::<C>()
    }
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
        ProvidedControl(self.0)
    }

    fn matches(control: &NativeController) -> bool {
        control.0.as_any().is::<C>()
    }

    fn recover(control: NativeController) -> Result<Self, NativeController> {
        if !Self::matches(&control) {
            return Err(control);
        }
        Ok(Self(
            control
                .0
                .as_any_mut()
                .downcast_mut::<C>()
                .expect("original provider type"),
        ))
    }
}
