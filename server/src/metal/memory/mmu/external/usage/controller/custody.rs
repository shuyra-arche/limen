//! Retain the exact device tree across native submission, withdrawal and refund.
use super::{
    Bound, Controller, Error, Leaf, LeafAccess, PreparedPage, RequesterBinding, Retiring, Tree,
    UsePhase, peer::Peer,
};
use crate::metal::{
    memory::mmu::{
        table::{RootAddress, TableError, TableId, TableProgress},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{ExternalAddress, PhysicalRange};

enum Stage<M: TableMaterial> {
    Idle(Tree<M>),
    Bound(Bound<M>),
    Retiring(Retiring<M>),
}

/// The slot is empty only while this exclusive owner moves its linear tree.
/// Every error restores the original material before returning.
pub(crate) struct Custody<M: TableMaterial>(Option<Stage<M>>);

impl<M: TableMaterial> Custody<M> {
    pub(crate) fn new(root: Tree<M>) -> Self {
        Self(Some(Stage::Idle(root)))
    }

    pub(crate) fn root_id(&self) -> Option<TableId> {
        match self.0.as_ref()? {
            Stage::Idle(root) => Some(root.id()),
            Stage::Bound(bound) => Some(bound.root_id()),
            Stage::Retiring(retirement) => retirement.root_id(),
        }
    }
    fn idle(&mut self) -> Option<&mut Tree<M>> {
        match self.0.as_mut()? {
            Stage::Idle(root) => Some(root),
            _ => None,
        }
    }
    pub(crate) fn is_idle(&self) -> bool {
        matches!(self.0, Some(Stage::Idle(_)))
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
        let root = self.idle().ok_or(TableError::State)?;
        unsafe { root.prepare_idle_page(address, physical, access, mode) }
    }

    /// # Safety
    /// Withdraw the original native bind and drain its accepted effects first.
    pub(crate) unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: TurnMode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        let Some(root) = self.idle() else {
            return Err((leaf, TableError::State));
        };
        unsafe { root.unmap_idle_page(leaf, mode) }
    }

    pub(crate) fn check_peer(
        &self,
        peer: &Peer,
        controller: &Controller,
        input: u32,
        address: &RootAddress,
        tag: u32,
    ) -> Result<(), Error> {
        let Some(Stage::Idle(root)) = self.0.as_ref() else {
            return Err(Error::State);
        };
        peer.check(controller, input, root, address, tag)
    }

    pub(crate) fn binding_address(
        &self,
        mode: TurnMode,
    ) -> Result<RootAddress, TableError<M::Error>> {
        let Some(Stage::Idle(tree)) = self.0.as_ref() else {
            return Err(TableError::State);
        };
        tree.observe_address(mode)
    }
    pub(crate) fn binding(&self) -> Option<RequesterBinding> {
        match self.0.as_ref()? {
            Stage::Bound(bound) => Some(bound.binding()),
            _ => None,
        }
    }
    pub(crate) fn binding_active(&self, original: RequesterBinding) -> Option<bool> {
        match self.0.as_ref()? {
            Stage::Bound(bound) => Some(bound.binding() == original && bound.active()),
            _ => None,
        }
    }

    pub(crate) fn observe_binding(
        &mut self,
        controller: &mut Controller,
    ) -> Result<UsePhase, Error> {
        let Some(Stage::Bound(bound)) = self.0.as_mut() else {
            return Err(Error::State);
        };
        bound.observe(controller)
    }

    /// # Safety
    /// The original requester is stopped and all accepted DMA has drained.
    pub(crate) unsafe fn begin_withdrawal(
        &mut self,
        controller: &mut Controller,
    ) -> Result<(), Error> {
        let Some(Stage::Bound(bound)) = self.0.as_mut() else {
            return Err(Error::State);
        };
        unsafe { bound.begin_withdrawal(controller) }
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
        let Some(Stage::Idle(root)) = self.0.take() else {
            unreachable!()
        };
        match unsafe { root.begin_binding(controller, address, input, tag) } {
            Ok(bound) => {
                let id = bound.binding();
                self.0 = Some(Stage::Bound(bound));
                Ok(id)
            }
            Err((root, error)) => {
                self.0 = Some(Stage::Idle(root));
                Err(error)
            }
        }
    }

    pub(crate) fn finish_withdrawal(&mut self) -> Result<(), Error> {
        if !matches!(self.0, Some(Stage::Bound(_))) {
            return Err(Error::State);
        }
        let Some(Stage::Bound(bound)) = self.0.take() else {
            unreachable!()
        };
        match bound.into_withdrawn_tree() {
            Ok(root) => {
                self.0 = Some(Stage::Idle(root));
                Ok(())
            }
            Err(bound) => {
                self.0 = Some(Stage::Bound(bound));
                Err(Error::State)
            }
        }
    }

    /// # Safety
    /// Logical admission has closed and the caller has settled all device leaves.
    pub(crate) unsafe fn retire(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        match self.0.as_mut().expect("original tree") {
            Stage::Bound(_) => return Ok(TableProgress::Pending),
            Stage::Retiring(retirement) => return retirement.advance(mode),
            Stage::Idle(_) => {}
        }
        let Some(Stage::Idle(root)) = self.0.take() else {
            unreachable!()
        };
        match unsafe { root.begin_retirement(mode) } {
            Ok(retirement) => {
                self.0 = Some(Stage::Retiring(retirement));
                Ok(TableProgress::Pending)
            }
            Err((root, error)) => {
                self.0 = Some(Stage::Idle(root));
                Err(error)
            }
        }
    }
}
