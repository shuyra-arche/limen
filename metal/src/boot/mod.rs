//! Compose original firmware facts and the verified major machine entry.

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub(crate) mod admission;
pub mod assembly;
pub mod treaty;

pub mod handoff;
#[cfg(limen_image = "elf")]
mod image;
