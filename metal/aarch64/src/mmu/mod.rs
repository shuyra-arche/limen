pub mod description;
pub mod format;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod installation;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod registers;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub use registers::*;
mod requester;
pub mod smmu;

#[cfg(test)]
#[path = "../../tests/mmu/format.rs"]
mod format_tests;
