//! RISC-V timebase.

#[cfg(all(target_os = "none", target_arch = "riscv64"))]
pub mod counter;
pub mod description;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
mod registers;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use registers::*;
