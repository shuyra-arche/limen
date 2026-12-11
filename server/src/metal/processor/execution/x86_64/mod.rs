//! Native x86_64 execution and portable save-profile checks.

#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) mod continuation;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) mod cooperative;
#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
pub(super) mod profile;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) mod runtime;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(in crate::metal) mod terminal;

#[cfg(all(limen_target, target_arch = "x86_64"))]
use metal::processor::execution::x86_64::{Execution, ExecutionSet};

#[cfg(all(limen_target, target_arch = "x86_64"))]
unsafe extern "Rust" {
    static LIMEN_X86_EXECUTION: ExecutionSet;
}

#[cfg(all(limen_target, target_arch = "x86_64"))]
fn execution() -> &'static ExecutionSet {
    unsafe { &LIMEN_X86_EXECUTION }
}

#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::dispatch)
}
