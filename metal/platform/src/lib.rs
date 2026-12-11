#![no_std]

//! Machine combinations available to trusted images.

#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod riscv64;

#[cfg(target_os = "uefi")]
pub mod uefi {
    #[cfg(target_arch = "aarch64")]
    pub use metal_aarch64::processor::Native as ProcessorMasking;
    #[cfg(target_arch = "x86_64")]
    pub use metal_x86_64::processor::Native as ProcessorMasking;
}
