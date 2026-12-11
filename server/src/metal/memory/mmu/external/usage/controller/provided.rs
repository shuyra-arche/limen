//! Image-supplied storage for an original typed device root lifecycle.

use super::source::{ProvidedControl, RequesterProvider};
use super::{Error, Leaf, LeafAccess, PreparedPage, RequesterBinding, UsePhase, typed::Owner};
use crate::metal::{
    identity::treaty::Generation,
    memory::mmu::{
        external::table::Root,
        table::{RootAddress, TableError, TableId, TableProgress},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use core::{any::Any, ptr};
use limen_treaty::model::{ExternalAddress, PhysicalRange};

/// A receipt naming one binding generation in its original resident slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    slot: usize,
    generation: Generation,
}

/// Prepaid storage for the original native root, binding and retirement.
/// The Image owns the slot before attachment and may recover it after return.
pub struct RootSlot<M: TableMaterial, C: RequesterProvider> {
    owner: Option<Owner<M, C>>,
    generation: Option<Generation>,
}

impl<M: TableMaterial, C: RequesterProvider> RootSlot<M, C> {
    pub const fn new() -> Self {
        Self {
            owner: None,
            generation: None,
        }
    }

    pub(super) fn install(&mut self, root: Root<M, C::Format>) {
        assert!(self.owner.is_none(), "available root slot");
        self.owner = Some(Owner::new(root));
    }

    pub(super) fn settle(&mut self) {
        assert!(self.owner().root_id().is_none(), "returned root slot");
        self.owner = None;
    }

    fn owner(&self) -> &Owner<M, C> {
        self.owner.as_ref().expect("occupied root slot")
    }

    fn owner_mut(&mut self) -> &mut Owner<M, C> {
        self.owner.as_mut().expect("occupied root slot")
    }

    fn receipt(&self, generation: Generation) -> RequesterBinding {
        RequesterBinding::Provided(Receipt {
            slot: ptr::from_ref(self).addr(),
            generation,
        })
    }
}

impl<M: TableMaterial, C: RequesterProvider> Default for RootSlot<M, C> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) trait StoredRoot<M: TableMaterial> {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn root_id(&self) -> Option<TableId>;
    fn is_idle(&self) -> bool;
    fn address(&self, mode: TurnMode) -> Result<RootAddress, TableError<M::Error>>;
    unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: TurnMode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>>;
    unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: TurnMode,
    ) -> Result<(), (Leaf, TableError<M::Error>)>;
    fn binding(&self) -> Option<(RequesterBinding, bool)>;
    unsafe fn bind(
        &mut self,
        controller: &mut ProvidedControl,
        address: &RootAddress,
        input: u32,
        tag: u32,
    ) -> Result<RequesterBinding, Error>;
    fn observe(&mut self, controller: &mut ProvidedControl) -> Result<UsePhase, Error>;
    unsafe fn begin_withdrawal(&mut self, controller: &mut ProvidedControl) -> Result<(), Error>;
    fn finish_withdrawal(&mut self) -> Result<(), Error>;
    unsafe fn retire(&mut self, mode: TurnMode) -> Result<TableProgress, TableError<M::Error>>;
}

impl<M: TableMaterial, C: RequesterProvider> StoredRoot<M> for RootSlot<M, C> {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn root_id(&self) -> Option<TableId> {
        self.owner().root_id()
    }

    fn is_idle(&self) -> bool {
        self.owner().idle().is_some()
    }

    fn address(&self, mode: TurnMode) -> Result<RootAddress, TableError<M::Error>> {
        self.owner()
            .idle()
            .ok_or(TableError::State)?
            .observe_address(mode)
    }

    unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: TurnMode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        unsafe {
            self.owner_mut()
                .prepare_idle_page(address, physical, access, mode)
        }
    }

    unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: TurnMode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        unsafe { self.owner_mut().unmap_idle_page(leaf, mode) }
    }

    fn binding(&self) -> Option<(RequesterBinding, bool)> {
        let (_, active) = self.owner().binding()?;
        Some((
            self.receipt(self.generation.expect("binding generation")),
            active,
        ))
    }

    unsafe fn bind(
        &mut self,
        controller: &mut ProvidedControl,
        address: &RootAddress,
        input: u32,
        tag: u32,
    ) -> Result<RequesterBinding, Error> {
        let controller = controller.get_mut::<C>().ok_or(Error::Scope)?;
        let generation = Generation::next(self.generation).ok_or(Error::Exhausted)?;
        unsafe { self.owner_mut().bind(controller, address, input, tag) }
            .map_err(|error| Error::Provider(C::report(error)))?;
        self.generation = Some(generation);
        Ok(self.receipt(generation))
    }

    fn observe(&mut self, controller: &mut ProvidedControl) -> Result<UsePhase, Error> {
        let controller = controller.get_mut::<C>().ok_or(Error::Scope)?;
        self.owner_mut()
            .observe(controller)
            .map_err(|error| Error::Provider(C::report(error)))
    }

    unsafe fn begin_withdrawal(&mut self, controller: &mut ProvidedControl) -> Result<(), Error> {
        let controller = controller.get_mut::<C>().ok_or(Error::Scope)?;
        unsafe { self.owner_mut().begin_withdrawal(controller) }
            .map_err(|error| Error::Provider(C::report(error)))
    }

    fn finish_withdrawal(&mut self) -> Result<(), Error> {
        self.owner_mut().finish_withdrawal()
    }

    unsafe fn retire(&mut self, mode: TurnMode) -> Result<TableProgress, TableError<M::Error>> {
        unsafe { self.owner_mut().retire(mode) }
    }
}
