//! One original PE's architected GIC CPU Interface.

#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
mod native;
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::interrupt::gic::Group1Operations;
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
pub(super) use native::local;
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
pub use native::{Claim, CpuInterface, Wake, available};
