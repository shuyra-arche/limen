//! Physical identity and checked local machine access for Processor consumers.

mod fault;
pub use fault::PageFaultCause;

#[cfg(any(limen_target, test))]
use super::executor::local as executor_local;
#[cfg(limen_target)]
pub use super::executor::local::Major;
pub(in crate::metal) use super::executor::local::Protection;

#[cfg(limen_target)]
pub(in crate::metal::processor) mod entry;
#[cfg(limen_target)]
pub mod extension;
#[cfg(any(limen_target, test))]
pub(in crate::metal::processor) mod local;
#[cfg(any(limen_target, test))]
pub(in crate::metal::processor) mod protection;

#[cfg(limen_target)]
pub(in crate::metal::processor) mod execution;
#[cfg(limen_target)]
pub(crate) use execution::DispatchIdentity;
#[cfg(limen_target)]
pub(crate) use execution::{
    Continuation, Dispatcher, LeaveReceipt, LocalExecution, MeterExit, TimerRecovery,
    cooperative_ready, cooperative_ready_in, current, stop_ready,
};
#[cfg(limen_target)]
pub use execution::{DispatchSet, Dispatchers, Preemption, RuntimeEntry};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchError {
    Bound,
    Busy,
    Capacity,
    Context,
    Gone,
    Unsupported,
}

/// Hardware identity of a logical processor in its original scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessorId(usize);

impl ProcessorId {
    pub const fn new(value: usize) -> Self {
        Self(value)
    }

    pub const fn get(self) -> usize {
        self.0
    }
}

/// Check the ordinary entry and return only its installed processor identity.
#[cfg(limen_target)]
pub(crate) fn try_current_processor() -> Option<ProcessorId> {
    Some(executor_local::ordinary_local()?.identity())
}

/// Protect a window of execution on the current verified CPU.
#[cfg(any(limen_target, test))]
pub(in crate::metal) fn protect() -> Option<Protection> {
    let local = executor_local::ordinary_local()?;
    Some(unsafe { local.acquire_protection() })
}

#[cfg(not(any(limen_target, test)))]
pub(in crate::metal) fn protect() -> Option<Protection> {
    None
}

/// Observe whether the current ordinary CPU has no outstanding protection.
#[cfg(any(limen_target, test))]
pub(crate) fn can_switch() -> bool {
    protect().is_some_and(|protection| protection.is_outer())
}

#[cfg(limen_target)]
pub(crate) use super::execution::runtime::{Capture, Handler};
#[cfg(limen_target)]
pub use super::execution::runtime::{Entry, InstallError, Interrupt, RuntimeTrap};
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use super::execution::runtime::{PageFault, PageFaultReport, Sources};

#[cfg(limen_target)]
pub(in crate::metal) use super::executor::backend::protection::wait_for_interrupt;

pub use super::execution::terminal::Console;
#[cfg(limen_target)]
pub use super::execution::terminal::Terminal;
#[cfg(limen_target)]
pub use super::executor::startup::minor::{Minor, StartError, Startup};

#[cfg(limen_target)]
pub use super::executor::local::{LocalStorage, stack::Stack};

#[cfg(limen_handoff = "sbi")]
pub use super::description::riscv64::cpu::RiscvCpus;
