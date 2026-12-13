#![no_std]

#[cfg(target_arch = "x86_64")]
pub mod cache;
pub mod chrono;
#[cfg(target_arch = "x86_64")]
pub mod device;
pub mod interrupt;
pub mod mmu;
pub mod processor;

#[cfg(test)]
extern crate std;

#[cfg(all(test, not(all(target_arch = "x86_64", target_os = "uefi"))))]
#[path = "processor/execution/profile.rs"]
mod profile;
