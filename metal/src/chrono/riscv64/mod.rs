//! RISC-V timebase.

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub mod counter;
pub mod description;
