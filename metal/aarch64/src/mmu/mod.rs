#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod registers;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub use registers::*;
mod requester;
pub mod smmu;
