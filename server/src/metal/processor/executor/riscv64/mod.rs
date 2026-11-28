#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) mod entry;
#[cfg(all(limen_target, target_arch = "riscv64", limen_firmware = "sbi"))]
mod major;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) mod minor;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) mod native;
