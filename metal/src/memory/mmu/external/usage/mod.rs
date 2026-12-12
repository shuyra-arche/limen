//! Native tree binding, edits and confirmed withdrawal.
use super::table::Format;
pub use crate::memory::mmu::device::TreeBinding;

use super::table::{LeafAccess, Root};
mod binding;
pub use binding::{Usage, UsagePhase};
mod edit;
pub use edit::{IdleEdit, Leaf};
pub mod controller;

use super::iommu;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    State,
    Scope,
    Exhausted,
    Provider(u32),
    Iommu(iommu::Error),
}
