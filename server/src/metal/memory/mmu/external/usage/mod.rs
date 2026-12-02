//! Native device tree binding, edits and confirmed withdrawal.
use super::table::{DeviceAccess, DeviceBinding, DeviceFormat, Root};
mod binding;
pub use binding::{Usage, UsagePhase};
mod edit;
pub use edit::{DeviceLeaf, IdleEdit};
pub mod controller;
