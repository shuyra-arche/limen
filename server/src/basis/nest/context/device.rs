//! Native material held in the original Nest Context position. Logical
//! admission and retirement stay with the same Nest and source workers.
use super::{CellPage, Error, TableId, TurnMode};
use crate::basis::cell::table::TableError;
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
#[cfg(target_arch = "x86_64")]
use crate::metal::memory::mmu::external::{amdvi, vtd};
use crate::metal::memory::mmu::{
    external::{
        iommu,
        table::{DeviceBinding, FrozenTree, TreeRetirement, TreeUse, TreeUsePhase},
    },
    table::TableProgress,
    treaty::BindingControl,
};

/// The exact frozen tree delivered by the platform. Each format retains the
/// original Cell table material and native descriptor layout.
pub enum DeviceRoot {
    Riscv(FrozenTree<CellPage, iommu::translation::Sv39>),
    #[cfg(target_arch = "aarch64")]
    Smmu(FrozenTree<CellPage, smmu::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Vtd(FrozenTree<CellPage, vtd::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(FrozenTree<CellPage, amdvi::translation::Format>),
}
impl From<FrozenTree<CellPage, iommu::translation::Sv39>> for DeviceRoot {
    fn from(tree: FrozenTree<CellPage, iommu::translation::Sv39>) -> Self {
        Self::Riscv(tree)
    }
}
#[cfg(target_arch = "aarch64")]
impl From<FrozenTree<CellPage, smmu::translation::Format>> for DeviceRoot {
    fn from(tree: FrozenTree<CellPage, smmu::translation::Format>) -> Self {
        Self::Smmu(tree)
    }
}
#[cfg(target_arch = "x86_64")]
impl From<FrozenTree<CellPage, vtd::translation::Format>> for DeviceRoot {
    fn from(tree: FrozenTree<CellPage, vtd::translation::Format>) -> Self {
        Self::Vtd(tree)
    }
}
#[cfg(target_arch = "x86_64")]
impl From<FrozenTree<CellPage, amdvi::translation::Format>> for DeviceRoot {
    fn from(tree: FrozenTree<CellPage, amdvi::translation::Format>) -> Self {
        Self::Amdvi(tree)
    }
}
pub(in crate::basis::nest) enum Controller {
    Riscv(iommu::Controller<'static>),
    #[cfg(target_arch = "aarch64")]
    Smmu(smmu::Controller<'static>),
    #[cfg(target_arch = "x86_64")]
    Vtd(vtd::Controller<'static>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(amdvi::Controller<'static>),
}

#[cfg(target_arch = "riscv64")]
pub type RequesterBinding = iommu::Binding;

#[cfg(not(target_arch = "riscv64"))]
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
#[cfg(not(target_arch = "riscv64"))]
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
pub(in crate::basis::nest) enum Retiring {
    Riscv(TreeRetirement<CellPage, iommu::translation::Sv39>),
    #[cfg(target_arch = "aarch64")]
    Smmu(TreeRetirement<CellPage, smmu::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Vtd(TreeRetirement<CellPage, vtd::translation::Format>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(TreeRetirement<CellPage, amdvi::translation::Format>),
}

type Use<F, C> = TreeUse<
    CellPage,
    F,
    <C as BindingControl>::Binding,
    <C as BindingControl>::Refresh,
    <C as BindingControl>::Command,
>;
pub(in crate::basis::nest) enum Bound {
    Riscv(Use<iommu::translation::Sv39, iommu::Controller<'static>>),
    #[cfg(target_arch = "aarch64")]
    Smmu(Use<smmu::translation::Format, smmu::Controller<'static>>),
    #[cfg(target_arch = "x86_64")]
    Vtd(Use<vtd::translation::Format, vtd::Controller<'static>>),
    #[cfg(target_arch = "x86_64")]
    Amdvi(Use<amdvi::translation::Format, amdvi::Controller<'static>>),
}

/// Perform the same joint logical operation with the original typed material.
macro_rules! with_root {
    ($root:expr, |$tree:ident| $body:expr) => {
        match $root {
            $crate::basis::nest::DeviceRoot::Riscv($tree) => $body,
            #[cfg(target_arch = "aarch64")]
            $crate::basis::nest::DeviceRoot::Smmu($tree) => $body,
            #[cfg(target_arch = "x86_64")]
            $crate::basis::nest::DeviceRoot::Vtd($tree) => $body,
            #[cfg(target_arch = "x86_64")]
            $crate::basis::nest::DeviceRoot::Amdvi($tree) => $body,
        }
    };
}
pub(in crate::basis::nest) use with_root;

impl DeviceRoot {
    pub(in crate::basis::nest) fn id(&self) -> TableId {
        with_root!(self, |tree| tree.id())
    }

    pub(in crate::basis::nest) unsafe fn begin_retirement(
        self,
        mode: TurnMode,
    ) -> Result<Retiring, (Self, TableError)> {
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

    pub(in crate::basis::nest) unsafe fn begin_binding(
        self,
        controller: &mut Controller,
        input: u32,
        tag: u32,
    ) -> Result<Bound, (Self, Error)> {
        match (self, controller) {
            (Self::Riscv(tree), Controller::Riscv(controller)) => {
                unsafe { tree.begin_native(controller, input, tag) }
                    .map(Bound::Riscv)
                    .map_err(|(tree, e)| (Self::Riscv(tree), Error::Iommu(e)))
            }
            #[cfg(target_arch = "aarch64")]
            (Self::Smmu(tree), Controller::Smmu(controller)) => {
                unsafe { tree.begin_native(controller, input, tag) }
                    .map(Bound::Smmu)
                    .map_err(|(tree, e)| (Self::Smmu(tree), Error::Smmu(e)))
            }
            #[cfg(target_arch = "x86_64")]
            (Self::Vtd(tree), Controller::Vtd(controller)) => {
                unsafe { tree.begin_native(controller, input, tag) }
                    .map(Bound::Vtd)
                    .map_err(|(tree, e)| (Self::Vtd(tree), Error::Vtd(e)))
            }
            #[cfg(target_arch = "x86_64")]
            (Self::Amdvi(tree), Controller::Amdvi(controller)) => {
                unsafe { tree.begin_native(controller, input, tag) }
                    .map(Bound::Amdvi)
                    .map_err(|(tree, e)| (Self::Amdvi(tree), Error::Amdvi(e)))
            }
            #[cfg(not(target_arch = "riscv64"))]
            (tree, _) => Err((tree, Error::Scope)),
        }
    }
}
impl Retiring {
    pub(in crate::basis::nest) fn advance(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError> {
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
pub(in crate::basis::nest) enum UsePhase {
    Pending,
    Active,
    Withdrawn,
}

impl Bound {
    pub(in crate::basis::nest) fn binding(&self) -> RequesterBinding {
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
    pub(in crate::basis::nest) fn active(&self) -> bool {
        match self {
            Self::Riscv(bound) => matches!(bound.phase(), TreeUsePhase::Active),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(bound) => matches!(bound.phase(), TreeUsePhase::Active),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(bound) => matches!(bound.phase(), TreeUsePhase::Active),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(bound) => matches!(bound.phase(), TreeUsePhase::Active),
        }
    }
    pub(in crate::basis::nest) fn observe(
        &mut self,
        controller: &mut Controller,
    ) -> Result<UsePhase, Error> {
        fn observe<C: DeviceBinding>(
            bound: &mut Use<C::Format, C>,
            controller: &mut C,
            error: impl FnOnce(C::Error) -> Error,
        ) -> Result<UsePhase, Error>
        where
            C::Error: PartialEq,
        {
            match bound.observe_native(controller) {
                Ok(TreeUsePhase::Active) => Ok(UsePhase::Active),
                Ok(TreeUsePhase::Withdrawn) => Ok(UsePhase::Withdrawn),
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
    pub(in crate::basis::nest) unsafe fn begin_withdrawal(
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
    pub(in crate::basis::nest) fn into_withdrawn_tree(self) -> Result<DeviceRoot, Self> {
        match self {
            Self::Riscv(bound) => bound
                .into_withdrawn_tree()
                .map(DeviceRoot::Riscv)
                .map_err(Self::Riscv),
            #[cfg(target_arch = "aarch64")]
            Self::Smmu(bound) => bound
                .into_withdrawn_tree()
                .map(DeviceRoot::Smmu)
                .map_err(Self::Smmu),
            #[cfg(target_arch = "x86_64")]
            Self::Vtd(bound) => bound
                .into_withdrawn_tree()
                .map(DeviceRoot::Vtd)
                .map_err(Self::Vtd),
            #[cfg(target_arch = "x86_64")]
            Self::Amdvi(bound) => bound
                .into_withdrawn_tree()
                .map(DeviceRoot::Amdvi)
                .map_err(Self::Amdvi),
        }
    }
}
