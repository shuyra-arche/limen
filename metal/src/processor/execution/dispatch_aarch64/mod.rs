//! Native aarch64 execution admission and dispatch.

pub(super) use crate::processor::execution::arm::{Frame, Saved};
pub(in crate::processor) mod binding;
pub(super) mod cooperative;
pub(super) mod runtime;
pub(crate) mod terminal;

use crate::processor::execution::arm::{Execution, ExecutionSet};

unsafe extern "Rust" {
    static LIMEN_ARM_EXECUTION: ExecutionSet;
}

pub(super) fn execution() -> &'static ExecutionSet {
    // The Image selects these operations before any execution entry.
    unsafe { &LIMEN_ARM_EXECUTION }
}

#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::dispatch)
}
