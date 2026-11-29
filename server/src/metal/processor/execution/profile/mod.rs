//! Admission of actual machine save shapes, with portable field checks.

#[cfg(any(test, all(limen_cooperative, target_arch = "aarch64")))]
pub(super) mod aarch64;
#[cfg(any(test, all(limen_cooperative, target_arch = "riscv64")))]
pub(super) mod riscv64;
#[cfg(any(test, all(limen_cooperative, target_arch = "x86_64")))]
pub(super) mod x86_64;
