//! Arm architected timebase.

#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
pub mod counter;
pub mod description;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod registers;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub use registers::*;
