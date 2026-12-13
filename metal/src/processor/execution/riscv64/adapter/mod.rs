//! Native riscv64 execution admission and dispatch.

pub(super) use crate::processor::execution::riscv64::{Frame, Saved};
pub(in crate::processor) mod binding;
pub(super) mod cooperative;

pub(super) mod runtime;
pub(crate) mod terminal;

use crate::processor::execution::riscv64::{Execution, ExecutionSet};

unsafe extern "Rust" {
    static LIMEN_RISCV_EXECUTION: ExecutionSet;
}

pub(super) fn execution() -> &'static ExecutionSet {
    unsafe { &LIMEN_RISCV_EXECUTION }
}

#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::CALLBACKS)
}
