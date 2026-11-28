//! Compose original firmware facts and the verified major machine entry.

#[cfg(limen_target)]
pub(in crate::metal) mod admission;
#[cfg(limen_firmware = "sbi")]
mod riscv64;
pub mod treaty;

// The current SBI image uses the original linked ELF layout.
// Image ownership is independent of firmware input admission.
#[cfg(limen_firmware = "sbi")]
pub(crate) use riscv64::{image, linked_stack};
