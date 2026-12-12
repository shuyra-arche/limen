#![no_std]
#![cfg_attr(all(target_arch = "aarch64", target_os = "uefi"), feature(fn_align))]

#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod cache;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod chrono;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod device;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod firmware;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod interrupt;
pub mod mmu;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod processor;

#[cfg(test)]
extern crate std;
