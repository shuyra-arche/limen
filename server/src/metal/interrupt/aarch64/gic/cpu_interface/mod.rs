//! One original PE's architected GIC CPU Interface.

#[cfg(all(limen_target, target_arch = "aarch64"))]
mod native;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) use native::local;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub use native::{Claim, CpuInterface, Wake, available};
