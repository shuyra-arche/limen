//! Installed local execution environments and their native controls.

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub(crate) mod aarch64;
pub(crate) mod local;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
mod registers;
#[cfg(limen_handoff = "sbi")]
pub(crate) mod riscv64;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(crate) mod startup;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
pub(crate) mod x86_64;

// All shared Executor functions use the same selected native backend.
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub(super) use self::aarch64 as backend;
#[cfg(limen_handoff = "sbi")]
pub(super) use self::riscv64 as backend;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
pub(super) use self::x86_64 as backend;
