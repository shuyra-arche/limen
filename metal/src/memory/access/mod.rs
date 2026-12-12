//! RAM and device access through established CPU address relationships.

pub mod treaty;

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub mod aarch64;
