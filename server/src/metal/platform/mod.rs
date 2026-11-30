//! Initial platform facts, firmware protocols and native image layouts.

pub mod boot;
pub mod description;
pub mod firmware;
pub(crate) mod handoff;
#[cfg(limen_image = "elf")]
mod image;
pub mod pci;
