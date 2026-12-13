//! Installed local execution environments and their native controls.

pub(crate) mod local;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
mod registers;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(crate) mod startup;

// Only the callback ABI is fixed here. Each Image binds its provider
// through the typed operations accepted by that ABI.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[cfg_attr(target_arch = "aarch64", path = "aarch64/mod.rs")]
#[cfg_attr(target_arch = "riscv64", path = "riscv64/mod.rs")]
#[cfg_attr(target_arch = "x86_64", path = "x86_64/mod.rs")]
pub(crate) mod backend;
