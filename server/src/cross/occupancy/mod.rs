//! Native entry and exit of the exact Room occupancy.
pub mod charge;
pub mod entry;
pub mod leave;
pub mod prepared;
pub mod stop;

mod error;
pub use error::Error;

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub mod peer;
