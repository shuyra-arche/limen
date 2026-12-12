#![no_std]

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod chrono;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod interrupt;
pub mod mmu;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod processor;

#[cfg(test)]
extern crate std;
