//! Bind complete machine profiles at the target dependency boundary.
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub mod aarch64;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub mod riscv64;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod x86_64;

#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub use aarch64 as machine;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use riscv64 as machine;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub use x86_64 as machine;
