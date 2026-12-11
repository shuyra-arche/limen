#![no_std]
#![cfg(all(target_arch = "x86_64", target_os = "uefi"))]

pub mod chrono;
pub mod interrupt;
pub mod mmu;
pub mod processor;
