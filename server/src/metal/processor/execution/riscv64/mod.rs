//! Native riscv64 execution and portable save-profile checks.

#[cfg(all(limen_cooperative, target_arch = "riscv64"))]
pub(super) mod continuation;
#[cfg(all(limen_cooperative, target_arch = "riscv64"))]
pub(super) mod cooperative;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal::processor) mod extension;
#[cfg(any(test, all(limen_cooperative, target_arch = "riscv64")))]
pub(super) mod profile;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) mod runtime;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) mod terminal;
