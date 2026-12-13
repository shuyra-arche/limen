#![no_std]
#![cfg_attr(all(target_arch = "riscv64", target_os = "none"), feature(fn_align))]

pub mod chrono;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod device;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod firmware;
pub mod interrupt;
pub mod mmu;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod processor;

#[cfg(test)]
extern crate std;

#[cfg(any(test, all(target_arch = "riscv64", target_os = "none")))]
mod sbi;

#[cfg(all(test, not(all(target_arch = "riscv64", target_os = "none"))))]
#[path = "processor/execution/profile.rs"]
mod profile;
