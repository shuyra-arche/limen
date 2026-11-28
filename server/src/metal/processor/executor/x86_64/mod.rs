#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) mod entry;
#[cfg(all(limen_target, target_arch = "x86_64", limen_firmware = "uefi"))]
pub(super) mod major;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) mod minor;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(in crate::metal) mod native;
