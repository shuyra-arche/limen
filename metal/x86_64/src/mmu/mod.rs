pub mod description;
pub mod format;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod installation;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod registers;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub use registers::*;
pub mod amdvi;
#[cfg(target_arch = "x86_64")]
mod requester;
#[cfg(test)]
#[path = "../../tests/mmu/firmware.rs"]
mod test_firmware;
pub mod vtd;

#[cfg(test)]
#[path = "../../tests/mmu/format.rs"]
mod format_tests;
