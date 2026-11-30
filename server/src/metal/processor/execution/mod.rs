//! Actual control-flow transfer and machine execution descriptions.

#[cfg(limen_cooperative)]
mod accounting;
#[cfg(limen_cooperative)]
pub(super) mod continuation;
#[cfg(limen_cooperative)]
pub(super) mod dispatcher;
#[cfg(limen_cooperative)]
pub(super) mod extension;
#[cfg(limen_target)]
pub(super) mod runtime;
pub(crate) mod terminal;

#[cfg(any(test, all(limen_target, target_arch = "aarch64")))]
pub(in crate::metal) mod aarch64;
#[cfg(any(test, all(limen_target, target_arch = "riscv64")))]
pub(in crate::metal) mod riscv64;
#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
pub(in crate::metal) mod x86_64;

// Native execution is selected once. Host tests compile only pure profiles.
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) use self::aarch64 as backend;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) use self::riscv64 as backend;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) use self::x86_64 as backend;
