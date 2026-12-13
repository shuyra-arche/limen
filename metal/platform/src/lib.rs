#![no_std]

//! Machine combinations available to trusted images.

pub mod qemu;

#[cfg(target_os = "uefi")]
pub mod uefi;
