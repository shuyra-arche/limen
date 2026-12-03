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

#[cfg(limen_cooperative)]
use super::table::{LeafAccess, Root};
#[cfg(limen_cooperative)]
mod binding;
#[cfg(limen_cooperative)]
pub use binding::{Usage, UsagePhase};
#[cfg(limen_cooperative)]
mod edit;
#[cfg(limen_cooperative)]
pub use edit::{IdleEdit, Leaf};
#[cfg(limen_cooperative)]
pub mod controller;
