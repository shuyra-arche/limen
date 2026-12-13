//! x86 time sources.

#[cfg(target_arch = "x86_64")]
pub mod counter;
pub mod description;
pub mod hpet;
#[cfg(target_arch = "x86_64")]
mod registers;
#[cfg(target_arch = "x86_64")]
pub use registers::*;
