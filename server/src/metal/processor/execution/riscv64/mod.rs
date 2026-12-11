//! Native riscv64 execution and portable save-profile checks.

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) mod continuation;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) mod cooperative;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal::processor) mod extension;
#[cfg(any(test, all(limen_target, target_arch = "riscv64")))]
pub(super) mod profile;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) mod runtime;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) mod terminal;

#[cfg(all(limen_target, target_arch = "riscv64"))]
use metal::processor::execution::riscv64::{Execution, ExecutionSet};

#[cfg(all(limen_target, target_arch = "riscv64"))]
unsafe extern "Rust" {
    static LIMEN_RISCV_EXECUTION: ExecutionSet;
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
fn execution() -> &'static ExecutionSet {
    unsafe { &LIMEN_RISCV_EXECUTION }
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::CALLBACKS)
}
