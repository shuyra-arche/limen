//! Hardware-selected binding control and its original typed effects.
use super::{Leaf, LeafAccess, edit::PreparedPage};
mod custody;
pub use custody::Custody;
pub mod peer;
mod provided;
pub use provided::RootSlot;
pub mod source;
mod typed;
pub use super::Error;
use crate::memory::mmu::{
    external::{iommu, table::Root},
    treaty::TableMaterial,
};

/// The exact frozen tree delivered by the platform. Each format retains the
/// original Cell table material and native descriptor layout.
pub enum Tree<M: TableMaterial> {
    Riscv(Root<M, iommu::translation::Sv39>),
}
impl<M: TableMaterial> From<Root<M, iommu::translation::Sv39>> for Tree<M> {
    fn from(tree: Root<M, iommu::translation::Sv39>) -> Self {
        Self::Riscv(tree)
    }
}
/// One retained hardware controller, selected during trusted platform construction.
pub enum Controller {
    Riscv(iommu::Controller<'static>),
    Provided(source::ProvidedControl),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequesterBinding {
    Riscv(iommu::Binding),
    Provided(provided::Receipt),
}
impl From<iommu::Binding> for RequesterBinding {
    fn from(binding: iommu::Binding) -> Self {
        Self::Riscv(binding)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UsePhase {
    Pending,
    Active,
    Withdrawn,
}
