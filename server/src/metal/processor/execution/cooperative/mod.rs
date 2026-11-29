//! Resident continuation shapes and private cooperative machine state.

mod context;
mod dispatcher;

pub(crate) use context::Context;
pub(crate) use dispatcher::{Dispatcher, LeaveReceipt, LocalExecution, start_runtime};

#[cfg(target_arch = "aarch64")]
pub(in crate::metal::processor::execution) mod aarch64;
#[cfg(target_arch = "riscv64")]
pub(in crate::metal::processor::execution) mod riscv64;
#[cfg(target_arch = "x86_64")]
pub(in crate::metal::processor::execution) mod x86_64;

#[cfg(target_arch = "aarch64")]
use aarch64 as native;
#[cfg(target_arch = "riscv64")]
use riscv64 as native;
#[cfg(target_arch = "x86_64")]
use x86_64 as native;

pub(crate) fn cooperative_ready() -> bool {
    native::ready()
}
