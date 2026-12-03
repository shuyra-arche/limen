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

#[cfg(limen_target)]
use super::table::{LeafAccess, Root};
#[cfg(limen_target)]
mod binding;
#[cfg(limen_target)]
pub use binding::{Usage, UsagePhase};
#[cfg(limen_target)]
mod edit;
#[cfg(limen_target)]
pub use edit::{IdleEdit, Leaf};
#[cfg(limen_target)]
pub mod controller;
