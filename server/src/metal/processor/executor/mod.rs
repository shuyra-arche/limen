//! Installed local execution environments and their native controls.

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(crate) mod aarch64;
pub(crate) mod local;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(crate) mod riscv64;
#[cfg(limen_target)]
pub(in crate::metal) mod startup;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(crate) mod x86_64;

// All shared Executor functions use the same selected native backend.
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) use self::aarch64 as backend;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) use self::riscv64 as backend;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) use self::x86_64 as backend;

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) use metal_aarch64::processor as native_protection;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) use metal_riscv64::processor as native_protection;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) use metal_x86_64::processor as native_protection;
