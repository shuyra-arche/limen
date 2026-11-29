//! Native aarch64 execution and portable save-profile checks.

#[cfg(all(limen_cooperative, target_arch = "aarch64"))]
pub(super) mod continuation;
#[cfg(all(limen_cooperative, target_arch = "aarch64"))]
pub(super) mod cooperative;
#[cfg(any(test, all(limen_cooperative, target_arch = "aarch64")))]
pub(super) mod profile;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) mod runtime;
#[cfg(all(limen_target, target_arch = "aarch64"))]
mod sme;
#[cfg(all(limen_target, target_arch = "aarch64"))]
mod sve;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(in crate::metal) mod terminal;
