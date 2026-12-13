//! Native x86_64 execution admission and dispatch.

pub(super) use crate::processor::execution::x86_64::{Frame, Saved};
pub(in crate::processor) mod binding;
pub(super) mod cooperative;
pub(super) mod runtime;
pub(crate) mod terminal;

use crate::processor::execution::x86_64::{Execution, ExecutionSet};

unsafe extern "Rust" {
    static LIMEN_X86_EXECUTION: ExecutionSet;
}

pub(super) fn execution() -> &'static ExecutionSet {
    unsafe { &LIMEN_X86_EXECUTION }
}

#[doc(hidden)]
pub const fn configure<E: Execution>() -> ExecutionSet {
    ExecutionSet::new::<E>(runtime::dispatch)
}
