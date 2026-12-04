//! Native tree binding, edits and confirmed withdrawal.
use super::table::Format;
use crate::metal::memory::mmu::treaty::BindingControl;
use limen_treaty::model::PhysicalAddress;

/// Match the admitted table hardware and build its real directory context.
pub trait TreeBinding: BindingControl {
    type Format: Format;
    fn tree_context(
        &self,
        format: Self::Format,
        root: PhysicalAddress,
        requester: u32,
        tag: u32,
    ) -> Result<Self::Context, Self::Error>;
    fn busy() -> Self::Error;
    fn stale() -> Self::Error;
}

use super::table::{LeafAccess, Root};
mod binding;
pub use binding::{Usage, UsagePhase};
mod edit;
pub use edit::{IdleEdit, Leaf};
pub mod controller;

use super::iommu;
#[cfg(target_arch = "aarch64")]
use super::smmu;
#[cfg(target_arch = "x86_64")]
use super::{amdvi, vtd};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    State,
    Scope,
    Iommu(iommu::Error),
    #[cfg(target_arch = "aarch64")]
    Smmu(smmu::Error),
    #[cfg(target_arch = "x86_64")]
    Vtd(vtd::Error),
    #[cfg(target_arch = "x86_64")]
    Amdvi(amdvi::Error),
}
