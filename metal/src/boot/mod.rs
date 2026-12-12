//! Compose original firmware facts and the verified major machine entry.

#[cfg(limen_target)]
pub(crate) mod admission;
pub mod treaty;

pub mod handoff;
#[cfg(limen_image = "elf")]
mod image;
