//! Retain the exact device tree across native submission, withdrawal and refund.
use super::{Bound, Controller, Error, RequesterBinding, Retiring, Tree, UsePhase};
use crate::metal::{
    memory::mmu::{
        table::{RootAddress, TableError, TableId, TableProgress},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};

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
    pub(crate) fn idle(&mut self) -> Option<&mut Tree<M>> {
        match self.0.as_mut()? {
            Stage::Idle(root) => Some(root),
            _ => None,
        }
    }
    pub(crate) fn is_idle(&self) -> bool {
        matches!(self.0, Some(Stage::Idle(_)))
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
