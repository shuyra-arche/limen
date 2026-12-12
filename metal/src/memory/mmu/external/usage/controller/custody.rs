//! Retain the exact device tree across native submission, withdrawal and refund.
use super::{
    Controller, Error, Leaf, LeafAccess, PreparedPage, RequesterBinding, RootSlot, UsePhase,
    peer::Peer, provided::StoredRoot, source::RequesterProvider,
};
use crate::memory::mmu::{
    external::table::Root,
    table::{RootAddress, TableError, TableId, TableProgress},
    treaty::TableMaterial,
};
use crate::model::{ExternalAddress, PhysicalRange};

/// The supplied slot owns the sole typed tree throughout withdrawal and retirement.
pub struct Custody<M: TableMaterial>(&'static mut dyn StoredRoot<M>);
impl<M: TableMaterial> Custody<M> {
    pub fn root_id(&self) -> Option<TableId> {
        self.0.root_id()
    }

    pub fn is_idle(&self) -> bool {
        self.0.is_idle()
    }

    pub fn provided<C: RequesterProvider>(
        root: Root<M, C::Format>,
        slot: &'static mut RootSlot<M, C>,
    ) -> Self {
        slot.install(root);
        Self(slot)
    }

    pub fn reclaim_slot<C: RequesterProvider>(self) -> Result<&'static mut RootSlot<M, C>, Self> {
        match self.0 {
            slot if slot.root_id().is_none() && slot.as_any().is::<RootSlot<M, C>>() => {
                let original = slot
                    .as_any_mut()
                    .downcast_mut::<RootSlot<M, C>>()
                    .expect("original root slot type");
                original.settle();
                Ok(original)
            }
            _ => Err(self),
        }
    }

    /// # Safety
    /// Keep the original tree idle and its material stable through this edit.
    pub unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: M::Mode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        unsafe { self.0.prepare_idle_page(address, physical, access, mode) }
    }

    /// # Safety
    /// Withdraw the original native bind and drain its accepted effects first.
    pub unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: M::Mode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        unsafe { self.0.unmap_idle_page(leaf, mode) }
    }

    pub fn check_peer(
        &self,
        peer: &Peer,
        controller: &Controller,
        input: u32,
        address: &RootAddress,
        tag: u32,
    ) -> Result<(), Error> {
        self.0.check_peer(peer, controller, input, address, tag)
    }

    pub fn advance_peer(
        &mut self,
        peer: &mut Peer,
        controller: &mut Controller,
        closing: bool,
    ) -> Result<bool, Error> {
        self.0.advance_peer(peer, controller, closing)
    }

    pub fn binding_address(&self, mode: M::Mode) -> Result<RootAddress, TableError<M::Error>> {
        self.0.address(mode)
    }

    fn binding_state(&self) -> Option<(RequesterBinding, bool)> {
        self.0.binding()
    }

    pub fn binding(&self) -> Option<RequesterBinding> {
        self.binding_state().map(|(binding, _)| binding)
    }

    pub fn binding_active(&self, original: RequesterBinding) -> Option<bool> {
        self.binding_state()
            .map(|(binding, active)| binding == original && active)
    }

    pub fn observe_binding(&mut self, controller: &mut Controller) -> Result<UsePhase, Error> {
        if self.binding().is_none() {
            return Err(Error::State);
        }
        self.0.observe(controller)
    }

    /// # Safety
    /// The original requester is stopped and all accepted DMA has drained.
    pub unsafe fn begin_withdrawal(&mut self, controller: &mut Controller) -> Result<(), Error> {
        if self.binding().is_none() {
            return Err(Error::State);
        }
        unsafe { self.0.begin_withdrawal(controller) }
    }

    /// # Safety
    /// The original qualified input is stopped and every possible prior DMA has drained.
    pub unsafe fn bind(
        &mut self,
        controller: &mut Controller,
        address: &RootAddress,
        input: u32,
        tag: u32,
    ) -> Result<RequesterBinding, Error> {
        if !self.is_idle() {
            return Err(Error::State);
        }
        unsafe { self.0.bind(controller, address, input, tag) }
    }

    pub fn finish_withdrawal(&mut self) -> Result<(), Error> {
        self.0.finish_withdrawal()
    }

    /// # Safety
    /// Logical admission has closed and the caller has settled all device leaves.
    pub unsafe fn retire(&mut self, mode: M::Mode) -> Result<TableProgress, TableError<M::Error>> {
        unsafe { self.0.retire(mode) }
    }
}
