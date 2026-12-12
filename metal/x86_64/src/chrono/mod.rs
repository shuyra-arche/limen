//! x86 time sources.

#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
pub mod counter;
pub mod description;
pub mod hpet;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod registers;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub use registers::*;
