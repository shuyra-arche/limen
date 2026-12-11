//! Retain the exact device tree across native submission, withdrawal and refund.
use super::{
    Controller, Error, Leaf, LeafAccess, PreparedPage, RequesterBinding, Tree, UsePhase,
    peer::Peer, typed::Owner,
};
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
#[cfg(target_arch = "x86_64")]
use crate::metal::memory::mmu::external::{amdvi, vtd};
use crate::metal::{
    memory::mmu::{
        external::iommu,
        table::{RootAddress, TableError, TableId, TableProgress},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{ExternalAddress, PhysicalRange};

enum Selected<M: TableMaterial> {
    Riscv(Owner<M, iommu::Controller<'static>>),
    #[cfg(target_arch = "aarch64")]
    Smmu(Owner<M, smmu::Controller<'static>>),
    #[cfg(target_arch = "x86_64")]
    Vtd(Owner<M, vtd::Controller<'static>>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(Owner<M, amdvi::Controller<'static>>),
}

/// Exclusive custody of the original selected root through all phases.
pub(crate) struct Custody<M: TableMaterial>(Selected<M>);

macro_rules! with_owner {
    ($selected:expr, |$owner:ident| $body:expr) => {
        match $selected {
            Selected::Riscv($owner) => $body,
            #[cfg(target_arch = "aarch64")]
            Selected::Smmu($owner) => $body,
            #[cfg(target_arch = "x86_64")]
            Selected::Vtd($owner) => $body,
            #[cfg(target_arch = "x86_64")]
            Selected::Amdvi($owner) => $body,
        }
    };
}

macro_rules! with_controller {
    ($selected:expr, $controller:expr, |$owner:ident, $native:ident, $error:ident| $body:expr) => {
        match ($selected, $controller) {
            (Selected::Riscv($owner), Controller::Riscv($native)) => {
                let $error = Error::Iommu;
                $body
            }
            #[cfg(target_arch = "aarch64")]
            (Selected::Smmu($owner), Controller::Smmu($native)) => {
                let $error = Error::Smmu;
                $body
            }
            #[cfg(target_arch = "x86_64")]
            (Selected::Vtd($owner), Controller::Vtd($native)) => {
                let $error = Error::Vtd;
                $body
            }
            #[cfg(target_arch = "x86_64")]
            (Selected::Amdvi($owner), Controller::Amdvi($native)) => {
                let $error = Error::Amdvi;
                $body
            }
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    };
}

impl<M: TableMaterial> Custody<M> {
    pub(crate) fn new(root: Tree<M>) -> Self {
        Self(match root {
            Tree::Riscv(root) => Selected::Riscv(Owner::new(root)),
            #[cfg(target_arch = "aarch64")]
            Tree::Smmu(root) => Selected::Smmu(Owner::new(root)),
            #[cfg(target_arch = "x86_64")]
            Tree::Vtd(root) => Selected::Vtd(Owner::new(root)),
            #[cfg(target_arch = "x86_64")]
            Tree::Amdvi(root) => Selected::Amdvi(Owner::new(root)),
        })
    }

    pub(crate) fn root_id(&self) -> Option<TableId> {
        with_owner!(&self.0, |owner| owner.root_id())
    }

    pub(crate) fn is_idle(&self) -> bool {
        with_owner!(&self.0, |owner| owner.idle().is_some())
    }

    /// # Safety
    /// Keep the original tree idle and its material stable through this edit.
    pub(crate) unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: TurnMode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        with_owner!(&mut self.0, |owner| unsafe {
            owner.prepare_idle_page(address, physical, access, mode)
        })
    }

    /// # Safety
    /// Withdraw the original native bind and drain its accepted effects first.
    pub(crate) unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: TurnMode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        with_owner!(&mut self.0, |owner| unsafe {
            owner.unmap_idle_page(leaf, mode)
        })
    }

    pub(crate) fn check_peer(
        &self,
        peer: &Peer,
        controller: &Controller,
        input: u32,
        address: &RootAddress,
        tag: u32,
    ) -> Result<(), Error> {
        if !self.is_idle() {
            return Err(Error::State);
        }
        match (&self.0, controller) {
            (Selected::Riscv(owner), Controller::Riscv(controller)) => {
                let root = owner.idle().expect("checked idle tree");
                peer.check(controller, input, root.id(), address, tag)
            }
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }

    pub(crate) fn binding_address(
        &self,
        mode: TurnMode,
    ) -> Result<RootAddress, TableError<M::Error>> {
        with_owner!(&self.0, |owner| owner
            .idle()
            .ok_or(TableError::State)?
            .observe_address(mode))
    }

    fn binding_state(&self) -> Option<(RequesterBinding, bool)> {
        with_owner!(&self.0, |owner| owner
            .binding()
            .map(|(binding, active)| (binding.into(), active)))
    }

    pub(crate) fn binding(&self) -> Option<RequesterBinding> {
        self.binding_state().map(|(binding, _)| binding)
    }

    pub(crate) fn binding_active(&self, original: RequesterBinding) -> Option<bool> {
        self.binding_state()
            .map(|(binding, active)| binding == original && active)
    }

    pub(crate) fn observe_binding(
        &mut self,
        controller: &mut Controller,
    ) -> Result<UsePhase, Error> {
        if self.binding().is_none() {
            return Err(Error::State);
        }
        with_controller!(&mut self.0, controller, |owner, native, error| {
            owner.observe(native).map_err(error)
        })
    }

    /// # Safety
    /// The original requester is stopped and all accepted DMA has drained.
    pub(crate) unsafe fn begin_withdrawal(
        &mut self,
        controller: &mut Controller,
    ) -> Result<(), Error> {
        if self.binding().is_none() {
            return Err(Error::State);
        }
        with_controller!(&mut self.0, controller, |owner, native, error| {
            unsafe { owner.begin_withdrawal(native) }.map_err(error)
        })
    }

    /// # Safety
    /// The original qualified input is stopped and every possible prior DMA has drained.
    pub(crate) unsafe fn bind(
        &mut self,
        controller: &mut Controller,
        address: &RootAddress,
        input: u32,
        tag: u32,
    ) -> Result<RequesterBinding, Error> {
        if !self.is_idle() {
            return Err(Error::State);
        }
        with_controller!(&mut self.0, controller, |owner, native, error| {
            unsafe { owner.bind(native, address, input, tag) }
                .map(Into::into)
                .map_err(error)
        })
    }

    pub(crate) fn finish_withdrawal(&mut self) -> Result<(), Error> {
        with_owner!(&mut self.0, |owner| owner.finish_withdrawal())
    }

    /// # Safety
    /// Logical admission has closed and the caller has settled all device leaves.
    pub(crate) unsafe fn retire(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        with_owner!(&mut self.0, |owner| unsafe { owner.retire(mode) })
    }
}
