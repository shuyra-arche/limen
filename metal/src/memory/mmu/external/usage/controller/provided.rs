//! Image-supplied storage for an original typed device root lifecycle.

use super::peer::{self, Peer};
use super::source::{ProvidedControl, RequesterProvider};
use super::{Error, Leaf, LeafAccess, PreparedPage, RequesterBinding, UsePhase, typed::Owner};
use crate::memory::mmu::{
    external::table::Root,
    table::{RootAddress, TableError, TableId, TableProgress},
    treaty::TableMaterial,
};
use crate::model::{ExternalAddress, PhysicalRange};
use core::num::NonZeroU32 as Generation;
use core::{any::Any, ptr};

/// A receipt naming one binding generation in its original resident slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    slot: usize,
    detail: Option<peer::Binding>,
    generation: Generation,
}

impl Receipt {
    pub fn detail(self) -> Option<peer::Binding> {
        self.detail
    }
}

/// Prepaid storage for the original native root, binding and retirement.
/// The Image owns the slot before attachment and may recover it after return.
pub struct RootSlot<M: TableMaterial, C: RequesterProvider> {
    owner: Option<Owner<M, C>>,
    peer: peer::Native<C>,
    generation: Option<Generation>,
}

impl<M: TableMaterial, C: RequesterProvider> RootSlot<M, C> {
    pub const fn new() -> Self {
        Self {
            owner: None,
            peer: peer::Native::Idle,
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
        Receipt {
            detail: self
                .owner()
                .binding()
                .and_then(|(binding, _)| C::describe(binding)),
            slot: ptr::from_ref(self).addr(),
            generation,
        }
    }
}

impl<M: TableMaterial, C: RequesterProvider> Default for RootSlot<M, C> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) trait StoredRoot<M: TableMaterial> {
    fn check_peer(
        &self,
        peer: &Peer,
        controller: &ProvidedControl,
        input: u32,
        address: &RootAddress,
        tag: u32,
    ) -> Result<(), Error>;
    fn advance_peer(
        &mut self,
        peer: &mut Peer,
        controller: &mut ProvidedControl,
        closing: bool,
    ) -> Result<bool, Error>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn root_id(&self) -> Option<TableId>;
    fn is_idle(&self) -> bool;
    fn address(&self, mode: M::Mode) -> Result<RootAddress, TableError<M::Error>>;
    unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: M::Mode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>>;
    unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: M::Mode,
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
    unsafe fn retire(&mut self, mode: M::Mode) -> Result<TableProgress, TableError<M::Error>>;
}

impl<M: TableMaterial, C: RequesterProvider> StoredRoot<M> for RootSlot<M, C> {
    fn check_peer(
        &self,
        peer: &Peer,
        controller: &ProvidedControl,
        input: u32,
        address: &RootAddress,
        tag: u32,
    ) -> Result<(), Error> {
        let id = self.owner().idle().ok_or(Error::State)?.id();
        if !address.matches(id) {
            return Err(Error::Scope);
        }
        controller.get::<C>().ok_or(Error::Scope)?.check_pair(
            input,
            peer.input(),
            address.physical(),
            tag,
        )
    }
    fn advance_peer(
        &mut self,
        peer: &mut Peer,
        controller: &mut ProvidedControl,
        closing: bool,
    ) -> Result<bool, Error> {
        let Some((binding, true)) = self.owner().binding() else {
            return Err(Error::State);
        };
        self.peer.advance_bound(
            peer,
            controller.get_mut::<C>().ok_or(Error::Scope)?,
            binding,
            closing,
        )
    }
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
        self.owner().is_idle()
    }

    fn address(&self, mode: M::Mode) -> Result<RootAddress, TableError<M::Error>> {
        self.owner().address(mode)
    }

    unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: M::Mode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        unsafe {
            self.owner_mut()
                .prepare_idle_page(address, physical, access, mode)
        }
    }

    unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: M::Mode,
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
        let generation =
            crate::memory::mmu::table::next_generation(self.generation).ok_or(Error::Exhausted)?;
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
        if !matches!(self.peer, peer::Native::Idle) {
            return Err(Error::State);
        }
        unsafe { self.owner_mut().begin_withdrawal(controller) }
            .map_err(|error| Error::Provider(C::report(error)))
    }

    fn finish_withdrawal(&mut self) -> Result<(), Error> {
        self.owner_mut().finish_withdrawal()
    }

    unsafe fn retire(&mut self, mode: M::Mode) -> Result<TableProgress, TableError<M::Error>> {
        unsafe { self.owner_mut().retire(mode) }
    }
}
