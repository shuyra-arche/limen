#![no_std]
#![cfg(all(target_arch = "x86_64", target_os = "uefi"))]

pub mod chrono;
pub mod mmu;
pub mod processor;
