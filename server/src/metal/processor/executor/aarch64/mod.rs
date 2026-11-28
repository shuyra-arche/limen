#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) mod entry;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) mod minor;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(in crate::metal) mod native;
