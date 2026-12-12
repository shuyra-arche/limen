//! Native riscv64 execution admission and dispatch.

pub(super) mod continuation;
pub(super) mod cooperative;
pub(in crate::processor) mod extension;
pub(super) mod runtime;
pub(crate) mod terminal;

use crate::processor::execution::riscv64::{Execution, ExecutionSet};

unsafe extern "Rust" {
    static LIMEN_RISCV_EXECUTION: ExecutionSet;
}

fn execution() -> &'static ExecutionSet {
    unsafe { &LIMEN_RISCV_EXECUTION }
}

#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::CALLBACKS)
}
