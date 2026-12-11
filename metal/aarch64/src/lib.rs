#![no_std]
#![cfg(all(target_arch = "aarch64", target_os = "uefi"))]
#![feature(fn_align)]

pub mod cache;
pub mod chrono;
pub mod device;
pub mod firmware;
pub mod interrupt;
pub mod mmu;
pub mod processor;
