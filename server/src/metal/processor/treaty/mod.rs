//! Physical identity and checked local machine access for Processor consumers.

mod fault;
pub use fault::{PageFaultCause, PageFaultOrigin, PageFaultReport, page_fault_supported};

#[cfg(any(limen_target, test))]
use super::executor::local as executor_local;
#[cfg(limen_handoff = "sbi")]
pub use super::executor::local::BootEntry;
#[cfg(limen_target)]
pub use super::executor::local::Major;
pub(in crate::metal) use super::executor::local::Protection;

#[cfg(limen_target)]
pub(in crate::metal::processor) mod entry;
pub mod extension;
#[cfg(any(limen_target, test))]
pub(in crate::metal::processor) mod local;
#[cfg(any(limen_target, test))]
pub(in crate::metal::processor) mod protection;
pub mod user;

#[cfg(limen_target)]
pub(in crate::metal::processor) mod execution;
pub(crate) use super::execution::accounting::MeterExit;
pub use super::execution::departure::DispatchSet;
pub(crate) use super::execution::departure::{DispatchIdentity, LeaveReceipt, TimerRecovery};
#[cfg(not(limen_target))]
pub use super::execution::unavailable::Interrupt;
#[cfg(not(limen_target))]
pub(crate) use super::execution::unavailable::{
    Continuation, Dispatcher, LocalExecution, cooperative_ready, cooperative_ready_in, current,
    stop_ready, stop_ready_in,
};
#[cfg(limen_target)]
pub(crate) use execution::{
    Continuation, Dispatcher, LocalExecution, cooperative_ready, cooperative_ready_in, current,
    funded_peer_supported, paired_context_supported, stop_ready, stop_ready_in,
};
#[cfg(limen_target)]
pub use execution::{Dispatchers, Preemption, RuntimeEntry};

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

#[cfg(not(limen_target))]
pub(crate) fn try_current_processor() -> Option<ProcessorId> {
    None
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
pub(crate) fn can_switch() -> bool {
    protect().is_some_and(|protection| protection.is_outer())
}

#[cfg(limen_target)]
pub(crate) use super::execution::runtime::{Capture, Handler};
#[cfg(limen_target)]
pub use super::execution::runtime::{Entry, InstallError, Interrupt, PageFault, RuntimeTrap};
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use super::execution::runtime::{
    PanicStack, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserReport,
    UserStart, UserTimedCapture, UserTimedReturn, UserTimerCapture, UserTimerError,
};
#[cfg(all(limen_target, target_arch = "riscv64", limen_firmware = "sbi"))]
pub use super::execution::runtime::{
    UserIpiCapture, UserIpiError, UserIpiReturn, UserSoftwareCapture,
};

#[cfg(limen_target)]
pub(in crate::metal) use super::executor::backend::protection::wait_for_interrupt;

pub use super::execution::terminal::{Console, Terminal};
#[cfg(limen_target)]
pub use super::executor::startup::minor::{Minor, StartError, Startup};

#[cfg(limen_target)]
pub use super::executor::local::{LocalStorage, stack::Stack};

#[cfg(limen_handoff = "sbi")]
pub use super::description::riscv64::cpu::RiscvCpus;

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use super::execution::runtime::{
    UserExternalCapture, UserExternalError, UserExternalReturn, UserPlicCapture,
};

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use super::execution::runtime::{UserTimerLease, UserTimerObservation, UserTimerStorage};

#[cfg(all(limen_target, target_arch = "riscv64", limen_firmware = "sbi"))]
pub use super::execution::runtime::{
    UserDoorbell, UserIpiLease, UserIpiObservation, UserIpiStorage,
};

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use super::execution::runtime::{
    PlicAperture, PlicService, UserPlicLease, UserPlicObservation, UserPlicResources,
    UserPlicStorage,
};
