//! Native aarch64 execution and portable save-profile checks.

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) mod continuation;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) mod cooperative;
#[cfg(any(test, all(limen_target, target_arch = "aarch64")))]
pub(super) mod profile;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) mod runtime;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(in crate::metal) mod terminal;

#[cfg(all(limen_target, target_arch = "aarch64"))]
use metal::processor::execution::arm::{Execution, ExecutionSet};

#[cfg(all(limen_target, target_arch = "aarch64"))]
unsafe extern "Rust" {
    static LIMEN_ARM_EXECUTION: ExecutionSet;
}

#[cfg(all(limen_target, target_arch = "aarch64"))]
fn execution() -> &'static ExecutionSet {
    // The Image selects these operations before any execution entry.
    unsafe { &LIMEN_ARM_EXECUTION }
}

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::dispatch)
}
