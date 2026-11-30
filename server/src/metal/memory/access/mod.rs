//! RAM and device access through established CPU address relationships.

pub mod treaty;

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(crate) mod aarch64;
