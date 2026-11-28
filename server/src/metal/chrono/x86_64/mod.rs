//! x86 time sources.

#[cfg(all(limen_target, target_arch = "x86_64"))]
pub mod counter;
pub mod description;
pub mod hpet;
