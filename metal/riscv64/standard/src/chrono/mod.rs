//! RISC-V timebase.

pub mod counter;
pub mod description;
#[cfg(target_arch = "riscv64")]
mod registers;
#[cfg(target_arch = "riscv64")]
pub use registers::*;
