//! The original typed root and its binding and retirement obligations.

use super::{PreparedPage, UsePhase};
use crate::metal::{
    memory::mmu::{
        external::{
            table::{LeafAccess, Root},
            usage::{Leaf, TreeBinding, Usage, UsagePhase},
        },
        table::{Retirement, RootAddress, TableError, TableId, TableProgress},
        treaty::{BindingControl, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{ExternalAddress, PhysicalRange};

type Use<M, C> = Usage<
    M,
    <C as TreeBinding>::Format,
    <C as BindingControl>::Binding,
    <C as BindingControl>::Refresh,
    <C as BindingControl>::Command,
>;

enum Stage<M: TableMaterial, C: TreeBinding> {
    Idle(Root<M, C::Format>),
    Bound(Use<M, C>),
    Retiring(Retirement<M, C::Format>),
}

/// One original tree, kept in its actual format across the whole transition.
pub(super) struct Owner<M: TableMaterial, C: TreeBinding>(Option<Stage<M, C>>);

impl<M: TableMaterial, C: TreeBinding> Owner<M, C> {
    pub(super) fn new(root: Root<M, C::Format>) -> Self {
        Self(Some(Stage::Idle(root)))
    }

    pub(super) fn root_id(&self) -> Option<TableId> {
        match self.0.as_ref()? {
            Stage::Idle(root) => Some(root.id()),
            Stage::Bound(bound) => Some(bound.tree_id()),
            Stage::Retiring(retirement) => retirement.root_id(),
        }
    }

    pub(super) fn idle(&self) -> Option<&Root<M, C::Format>> {
        match self.0.as_ref()? {
            Stage::Idle(root) => Some(root),
            _ => None,
        }
    }

    pub(super) fn is_idle(&self) -> bool {
        self.idle().is_some()
    }

    pub(super) fn address(&self, mode: TurnMode) -> Result<RootAddress, TableError<M::Error>> {
        self.idle().ok_or(TableError::State)?.observe_address(mode)
    }

    pub(super) unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: TurnMode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        let Some(Stage::Idle(root)) = self.0.as_mut() else {
            return Err(TableError::State);
        };
        unsafe { root.edit_idle() }.prepare_page(address, physical, access, mode)
    }

    pub(super) unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: TurnMode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        let Some(Stage::Idle(root)) = self.0.as_mut() else {
            return Err((leaf, TableError::State));
        };
        unsafe { root.edit_idle() }.unmap_page(leaf, mode)
    }

    pub(super) fn binding(&self) -> Option<(C::Binding, bool)> {
        let Stage::Bound(bound) = self.0.as_ref()? else {
            return None;
        };
        Some((bound.binding(), matches!(bound.phase(), UsagePhase::Active)))
    }

    pub(super) unsafe fn bind(
        &mut self,
        controller: &mut C,
        address: &RootAddress,
        input: u32,
        tag: u32,
    ) -> Result<C::Binding, C::Error> {
        if self.idle().is_none() {
            return Err(C::busy());
        }
        let Some(Stage::Idle(root)) = self.0.take() else {
            unreachable!("checked idle tree")
        };
        match unsafe { root.begin_native(controller, address, input, tag) } {
            Ok(bound) => {
                let original = bound.binding();
                self.0 = Some(Stage::Bound(bound));
                Ok(original)
            }
            Err((root, error)) => {
                self.0 = Some(Stage::Idle(root));
                Err(error)
            }
        }
    }

    pub(super) fn observe(&mut self, controller: &mut C) -> Result<UsePhase, C::Error>
    where
        C::Error: PartialEq,
    {
        let Some(Stage::Bound(bound)) = self.0.as_mut() else {
            return Err(C::stale());
        };
        match bound.observe_native(controller) {
            Ok(UsagePhase::Active) => Ok(UsePhase::Active),
            Ok(UsagePhase::Withdrawn) => Ok(UsePhase::Withdrawn),
            Ok(_) => Ok(UsePhase::Pending),
            Err(error) if error == C::busy() => Ok(UsePhase::Pending),
            Err(error) => Err(error),
        }
    }

    pub(super) unsafe fn begin_withdrawal(&mut self, controller: &mut C) -> Result<(), C::Error> {
        let Some(Stage::Bound(bound)) = self.0.as_mut() else {
            return Err(C::stale());
        };
        unsafe { bound.withdraw_native(controller) }
    }

    pub(super) fn finish_withdrawal(&mut self) -> Result<(), super::Error> {
        if !matches!(self.0, Some(Stage::Bound(_))) {
            return Err(super::Error::State);
        }
        let Some(Stage::Bound(bound)) = self.0.take() else {
            unreachable!("checked bound tree")
        };
        match bound.into_withdrawn_tree() {
            Ok(root) => {
                self.0 = Some(Stage::Idle(root));
                Ok(())
            }
            Err(bound) => {
                self.0 = Some(Stage::Bound(bound));
                Err(super::Error::State)
            }
        }
    }

    pub(super) unsafe fn retire(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        match self.0.as_mut().expect("original tree") {
            Stage::Bound(_) => return Ok(TableProgress::Pending),
            Stage::Retiring(retirement) => return retirement.advance(mode),
            Stage::Idle(_) => {}
        }
        let Some(Stage::Idle(root)) = self.0.take() else {
            unreachable!("checked idle tree")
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
