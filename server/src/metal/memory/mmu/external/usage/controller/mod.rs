//! Hardware-selected binding control and its original typed effects.
use super::{Leaf, LeafAccess, edit::PreparedPage};
mod custody;
pub(crate) use custody::Custody;
pub(crate) mod peer;
mod provided;
pub use provided::RootSlot;
pub mod source;
mod typed;
pub use super::Error;
#[cfg(target_arch = "aarch64")]
use crate::metal::memory::mmu::external::smmu;
#[cfg(target_arch = "x86_64")]
use crate::metal::memory::mmu::external::{amdvi, vtd};
use crate::metal::memory::mmu::{
    external::{iommu, table::Root},
    treaty::TableMaterial,
};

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
    Provided(source::ProvidedControl),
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
    Provided(provided::Receipt),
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UsePhase {
    Pending,
    Active,
    Withdrawn,
}
