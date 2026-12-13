#![no_std]
#![cfg_attr(all(target_arch = "riscv64", target_os = "none"), feature(fn_align))]

#[cfg(target_arch = "riscv64")]
pub mod cache;
pub mod chrono;
#[cfg(target_arch = "riscv64")]
pub mod device;
#[cfg(any(test, target_arch = "riscv64"))]
pub mod firmware;
pub mod interrupt;
pub mod mmu;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod processor;

#[cfg(test)]
extern crate std;

#[cfg(all(test, not(all(target_arch = "riscv64", target_os = "none"))))]
#[path = "processor/execution/profile.rs"]
mod profile;
