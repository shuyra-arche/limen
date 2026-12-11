#![no_std]

//! Machine combinations available to trusted images.

#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod riscv64;

#[cfg(target_os = "uefi")]
pub mod uefi;
