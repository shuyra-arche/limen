#![no_std]
#![cfg_attr(all(target_arch = "riscv64", target_os = "none"), feature(fn_align))]

#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod chrono;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod device;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod firmware;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod interrupt;
pub mod mmu;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod processor;

#[cfg(test)]
extern crate std;
