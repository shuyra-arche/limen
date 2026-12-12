#![no_std]

pub mod chrono;
pub mod interrupt;
pub mod mmu;
pub mod processor;

#[cfg(test)]
extern crate std;

#[cfg(any(test, all(target_arch = "x86_64", target_os = "uefi")))]
mod execution_profile;
