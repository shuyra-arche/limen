//! Arm architected timebase.

pub mod counter;
pub mod description;
#[cfg(target_arch = "aarch64")]
mod registers;
#[cfg(target_arch = "aarch64")]
pub use registers::*;
