//! Hardware-selected binding control and its original typed effects.
use super::{Leaf, LeafAccess, edit::PreparedPage};
mod custody;
pub(crate) use custody::Custody;
pub(crate) mod peer;
pub mod source;
pub use super::Error;
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
#[cfg(target_arch = "x86_64")]
use crate::metal::memory::mmu::external::{amdvi, vtd};
use crate::metal::memory::mmu::{
    external::{
        iommu,
        table::Root,
        usage::TreeBinding,
        usage::{Usage, UsagePhase},
    },
    table::{Retirement, RootAddress, TableError, TableId, TableProgress},
    treaty::{BindingControl, TableMaterial},
};
use crate::metal::sync::treaty::TurnMode;
use limen_treaty::model::{ExternalAddress, PhysicalRange};

/// The exact frozen tree delivered by the platform. Each format retains the
/// original Cell table material and native descriptor layout.
pub enum Tree<M: TableMaterial> {
    Riscv(Root<M, iommu::translation::Sv39>),
    #[cfg(target_arch = "aarch64")]
    Smmu(Root<M, smmu::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Vtd(Root<M, vtd::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(Root<M, amdvi::translation::Format>),
}
impl<M: TableMaterial> From<Root<M, iommu::translation::Sv39>> for Tree<M> {
    fn from(tree: Root<M, iommu::translation::Sv39>) -> Self {
        Self::Riscv(tree)
    }
}
#[cfg(target_arch = "aarch64")]
impl<M: TableMaterial> From<Root<M, smmu::translation::Format>> for Tree<M> {
    fn from(tree: Root<M, smmu::translation::Format>) -> Self {
        Self::Smmu(tree)
    }
}
#[cfg(target_arch = "x86_64")]
impl<M: TableMaterial> From<Root<M, vtd::translation::Format>> for Tree<M> {
    fn from(tree: Root<M, vtd::translation::Format>) -> Self {
        Self::Vtd(tree)
    }
}
#[cfg(target_arch = "x86_64")]
impl<M: TableMaterial> From<Root<M, amdvi::translation::Format>> for Tree<M> {
    fn from(tree: Root<M, amdvi::translation::Format>) -> Self {
        Self::Amdvi(tree)
    }
}
/// One retained hardware controller, selected during trusted platform construction.
pub enum Controller {
    Riscv(iommu::Controller<'static>),
    #[cfg(target_arch = "aarch64")]
    Smmu(smmu::Controller<'static>),
    #[cfg(target_arch = "x86_64")]
    Vtd(vtd::Controller<'static>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(amdvi::Controller<'static>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequesterBinding {
    Riscv(iommu::Binding),
    #[cfg(target_arch = "aarch64")]
    Smmu(smmu::Binding),
    #[cfg(target_arch = "x86_64")]
    Vtd(vtd::binding::Binding),
    #[cfg(target_arch = "x86_64")]
    Amdvi(amdvi::binding::Binding),
}
impl From<iommu::Binding> for RequesterBinding {
    fn from(binding: iommu::Binding) -> Self {
        Self::Riscv(binding)
    }
}
#[cfg(target_arch = "aarch64")]
impl From<smmu::Binding> for RequesterBinding {
    fn from(binding: smmu::Binding) -> Self {
        Self::Smmu(binding)
    }
}
#[cfg(target_arch = "x86_64")]
impl From<vtd::binding::Binding> for RequesterBinding {
    fn from(binding: vtd::binding::Binding) -> Self {
        Self::Vtd(binding)
    }
}
#[cfg(target_arch = "x86_64")]
impl From<amdvi::binding::Binding> for RequesterBinding {
    fn from(binding: amdvi::binding::Binding) -> Self {
        Self::Amdvi(binding)
    }
}
pub(crate) enum Retiring<M: TableMaterial> {
    Riscv(Retirement<M, iommu::translation::Sv39>),
    #[cfg(target_arch = "aarch64")]
    Smmu(Retirement<M, smmu::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Vtd(Retirement<M, vtd::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(Retirement<M, amdvi::translation::Format>),
}

impl<M: TableMaterial> Retiring<M> {
    fn root_id(&self) -> Option<TableId> {
        match self {
            Self::Riscv(retirement) => retirement.root_id(),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(retirement) => retirement.root_id(),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(retirement) => retirement.root_id(),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(retirement) => retirement.root_id(),
        }
    }
}

type Use<M, F, C> = Usage<
    M,
    F,
    <C as BindingControl>::Binding,
    <C as BindingControl>::Refresh,
    <C as BindingControl>::Command,
>;
pub(crate) enum Bound<M: TableMaterial> {
    Riscv(Use<M, iommu::translation::Sv39, iommu::Controller<'static>>),
    #[cfg(target_arch = "aarch64")]
    Smmu(Use<M, smmu::translation::Format, smmu::Controller<'static>>),
    #[cfg(target_arch = "x86_64")]
    Vtd(Use<M, vtd::translation::Format, vtd::Controller<'static>>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(Use<M, amdvi::translation::Format, amdvi::Controller<'static>>),
}

impl<M: TableMaterial> Bound<M> {
    fn root_id(&self) -> TableId {
        match self {
            Self::Riscv(bound) => bound.tree_id(),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(bound) => bound.tree_id(),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(bound) => bound.tree_id(),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(bound) => bound.tree_id(),
        }
    }
}

/// Perform the same joint logical operation with the original typed material.
macro_rules! with_root {
    ($root:expr, |$tree:ident| $body:expr) => {
        match $root {
            $crate::metal::memory::mmu::external::usage::controller::Tree::Riscv($tree) => $body,
            #[cfg(target_arch = "aarch64")]
            $crate::metal::memory::mmu::external::usage::controller::Tree::Smmu($tree) => $body,
            #[cfg(target_arch = "x86_64")]
            $crate::metal::memory::mmu::external::usage::controller::Tree::Vtd($tree) => $body,
            #[cfg(target_arch = "x86_64")]
            $crate::metal::memory::mmu::external::usage::controller::Tree::Amdvi($tree) => $body,
        }
    };
}
impl<M: TableMaterial> Tree<M> {
    pub(crate) fn id(&self) -> TableId {
        with_root!(self, |tree| tree.id())
    }

    pub(crate) fn observe_address(
        &self,
        mode: TurnMode,
    ) -> Result<RootAddress, TableError<M::Error>> {
        with_root!(self, |tree| tree.observe_address(mode))
    }

    /// # Safety
    /// Keep the original tree idle and its backing stable through the edit.
    pub(crate) unsafe fn prepare_idle_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        mode: TurnMode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        with_root!(self, |tree| {
            unsafe { tree.edit_idle() }.prepare_page(address, physical, access, mode)
        })
    }

    /// # Safety
    /// All original walks and DMA effects have settled, and the tree is idle.
    pub(crate) unsafe fn unmap_idle_page(
        &mut self,
        leaf: Leaf,
        mode: TurnMode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        with_root!(self, |tree| unsafe { tree.edit_idle() }
            .unmap_page(leaf, mode))
    }

    pub(crate) unsafe fn begin_retirement(
        self,
        mode: TurnMode,
    ) -> Result<Retiring<M>, (Self, TableError<M::Error>)> {
        match self {
            Self::Riscv(tree) => unsafe { tree.begin_retirement(mode) }
                .map(Retiring::Riscv)
                .map_err(|(tree, e)| (Self::Riscv(tree), e)),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(tree) => unsafe { tree.begin_retirement(mode) }
                .map(Retiring::Smmu)
                .map_err(|(tree, e)| (Self::Smmu(tree), e)),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(tree) => unsafe { tree.begin_retirement(mode) }
                .map(Retiring::Vtd)
                .map_err(|(tree, e)| (Self::Vtd(tree), e)),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(tree) => unsafe { tree.begin_retirement(mode) }
                .map(Retiring::Amdvi)
                .map_err(|(tree, e)| (Self::Amdvi(tree), e)),
        }
    }

    pub(crate) unsafe fn begin_binding(
        self,
        controller: &mut Controller,
        address: &RootAddress,
        input: u32,
        tag: u32,
    ) -> Result<Bound<M>, (Self, Error)> {
        match (self, controller) {
            (Self::Riscv(tree), Controller::Riscv(controller)) => {
                unsafe { tree.begin_native(controller, address, input, tag) }
                    .map(Bound::Riscv)
                    .map_err(|(tree, e)| (Self::Riscv(tree), Error::Iommu(e)))
            }
            #[cfg(target_arch = "aarch64")]
            (Self::Smmu(tree), Controller::Smmu(controller)) => {
                unsafe { tree.begin_native(controller, address, input, tag) }
                    .map(Bound::Smmu)
                    .map_err(|(tree, e)| (Self::Smmu(tree), Error::Smmu(e)))
            }
            #[cfg(target_arch = "x86_64")]
            (Self::Vtd(tree), Controller::Vtd(controller)) => {
                unsafe { tree.begin_native(controller, address, input, tag) }
                    .map(Bound::Vtd)
                    .map_err(|(tree, e)| (Self::Vtd(tree), Error::Vtd(e)))
            }
            #[cfg(target_arch = "x86_64")]
            (Self::Amdvi(tree), Controller::Amdvi(controller)) => {
                unsafe { tree.begin_native(controller, address, input, tag) }
                    .map(Bound::Amdvi)
                    .map_err(|(tree, e)| (Self::Amdvi(tree), Error::Amdvi(e)))
            }
            #[cfg(not(target_arch = "riscv64"))]
            (tree, _) => Err((tree, Error::Scope)),
        }
    }
}
impl<M: TableMaterial> Retiring<M> {
    pub(crate) fn advance(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        match self {
            Self::Riscv(retiring) => retiring.advance(mode),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(retiring) => retiring.advance(mode),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(retiring) => retiring.advance(mode),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(retiring) => retiring.advance(mode),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UsePhase {
    Pending,
    Active,
    Withdrawn,
}

impl<M: TableMaterial> Bound<M> {
    pub(crate) fn binding(&self) -> RequesterBinding {
        match self {
            Self::Riscv(bound) => bound.binding().into(),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(bound) => bound.binding().into(),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(bound) => bound.binding().into(),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(bound) => bound.binding().into(),
        }
    }
    pub(crate) fn active(&self) -> bool {
        match self {
            Self::Riscv(bound) => matches!(bound.phase(), UsagePhase::Active),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(bound) => matches!(bound.phase(), UsagePhase::Active),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(bound) => matches!(bound.phase(), UsagePhase::Active),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(bound) => matches!(bound.phase(), UsagePhase::Active),
        }
    }
    pub(crate) fn observe(&mut self, controller: &mut Controller) -> Result<UsePhase, Error> {
        fn observe<M: TableMaterial, C: TreeBinding>(
            bound: &mut Use<M, C::Format, C>,
            controller: &mut C,
            error: impl FnOnce(C::Error) -> Error,
        ) -> Result<UsePhase, Error>
        where
            C::Error: PartialEq,
        {
            match bound.observe_native(controller) {
                Ok(UsagePhase::Active) => Ok(UsePhase::Active),
                Ok(UsagePhase::Withdrawn) => Ok(UsePhase::Withdrawn),
                Ok(_) => Ok(UsePhase::Pending),
                Err(e) if e == C::busy() => Ok(UsePhase::Pending),
                Err(e) => Err(error(e)),
            }
        }
        match (self, controller) {
            (Self::Riscv(bound), Controller::Riscv(c)) => observe(bound, c, Error::Iommu),
            #[cfg(target_arch = "aarch64")]
            (Self::Smmu(bound), Controller::Smmu(c)) => observe(bound, c, Error::Smmu),
            #[cfg(target_arch = "x86_64")]
            (Self::Vtd(bound), Controller::Vtd(c)) => observe(bound, c, Error::Vtd),
            #[cfg(target_arch = "x86_64")]
            (Self::Amdvi(bound), Controller::Amdvi(c)) => observe(bound, c, Error::Amdvi),
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }
    pub(crate) unsafe fn begin_withdrawal(
        &mut self,
        controller: &mut Controller,
    ) -> Result<(), Error> {
        match (self, controller) {
            (Self::Riscv(bound), Controller::Riscv(controller)) => {
                unsafe { bound.withdraw_native(controller) }.map_err(Error::Iommu)
            }
            #[cfg(target_arch = "aarch64")]
            (Self::Smmu(bound), Controller::Smmu(controller)) => {
                unsafe { bound.withdraw_native(controller) }.map_err(Error::Smmu)
            }
            #[cfg(target_arch = "x86_64")]
            (Self::Vtd(bound), Controller::Vtd(controller)) => {
                unsafe { bound.withdraw_native(controller) }.map_err(Error::Vtd)
            }
            #[cfg(target_arch = "x86_64")]
            (Self::Amdvi(bound), Controller::Amdvi(controller)) => {
                unsafe { bound.withdraw_native(controller) }.map_err(Error::Amdvi)
            }
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }
    pub(crate) fn into_withdrawn_tree(self) -> Result<Tree<M>, Self> {
        match self {
            Self::Riscv(bound) => bound
                .into_withdrawn_tree()
                .map(Tree::Riscv)
                .map_err(Self::Riscv),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(bound) => bound
                .into_withdrawn_tree()
                .map(Tree::Smmu)
                .map_err(Self::Smmu),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(bound) => bound
                .into_withdrawn_tree()
                .map(Tree::Vtd)
                .map_err(Self::Vtd),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(bound) => bound
                .into_withdrawn_tree()
                .map(Tree::Amdvi)
                .map_err(Self::Amdvi),
        }
    }
}
