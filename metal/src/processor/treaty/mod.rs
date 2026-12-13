//! Physical identity and checked local machine access for Processor consumers.

mod fault;
pub mod stack;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use super::{
    execution::terminal::trap::{SECONDARY, arm_secondary},
    executor::local::PANIC_OFFSET,
};
pub use fault::{PageFaultCause, PageFaultOrigin, PageFaultReport, page_fault_supported};

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
use super::executor::local as executor_local;
#[cfg(limen_handoff = "sbi")]
pub use super::executor::local::BootEntry;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use super::executor::local::Major;
pub use super::executor::local::{LocalSupply, Protection};

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use crate::processor::local::RegisterSet;

/// Define the immutable processor register operations of one linked Image.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_processor_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_PROCESSOR_REGISTERS: $crate::processor::treaty::RegisterSet =
            $crate::processor::treaty::RegisterSet::new::<$registers>();
    };
}

// The provider type is supplied by the Image at each macro invocation.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use super::execution::backend::binding::*;

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(in crate::processor) mod entry;
pub mod extension;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(in crate::processor) use crate::processor::local;
pub mod user;

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(in crate::processor) mod execution;
pub use super::execution::accounting::MeterExit;
pub use super::execution::departure::DispatchSet;
pub use super::execution::departure::RuntimeEntry;
pub use super::execution::departure::{DispatchIdentity, LeaveReceipt, TimerRecovery};
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub use super::execution::unavailable::Interrupt;
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub use super::execution::unavailable::{
    Continuation, Dispatcher, Dispatchers, LocalExecution, Major, cooperative_ready,
    cooperative_ready_in, current, funded_peer_supported, paired_context_supported, stop_ready,
    stop_ready_in,
};
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub use super::execution::unavailable::{Minor, arm_secondary};
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use execution::{
    Continuation, Dispatcher, LocalExecution, cooperative_ready, cooperative_ready_in, current,
    funded_peer_supported, paired_context_supported, stop_ready, stop_ready_in,
};
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use execution::{Dispatchers, Preemption};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchError {
    Bound,
    Busy,
    Capacity,
    Context,
    Gone,
    Unsupported,
}

pub use crate::processor::ProcessorId;

/// Check the ordinary entry and return only its installed processor identity.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub fn try_current_processor() -> Option<ProcessorId> {
    Some(executor_local::ordinary_local()?.identity())
}

#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub fn try_current_processor() -> Option<ProcessorId> {
    None
}

/// Protect a window of execution on the current verified CPU.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub fn protect() -> Option<Protection> {
    let local = executor_local::ordinary_local()?;
    Some(unsafe { local.acquire_protection() })
}

#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub fn protect() -> Option<Protection> {
    None
}

/// Observe whether the current ordinary CPU has no outstanding protection.
pub fn can_switch() -> bool {
    protect().is_some_and(|protection| protection.is_outer())
}

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use super::execution::runtime::{Capture, Handler};
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use super::execution::runtime::{Entry, InstallError, Interrupt, PageFault, RuntimeTrap};
#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use super::execution::runtime::{
    PanicStack, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserReport,
    UserStart, UserTimedCapture, UserTimedReturn, UserTimerCapture, UserTimerError,
};
#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use super::execution::runtime::{
    UserIpiCapture, UserIpiError, UserIpiReturn, UserSoftwareCapture,
};

/// Wait through the hardware profile of the current ordinary entry.
///
/// # Safety
/// The caller retains the admitted wake route, has masked local dispatch and
/// holds no borrow reachable by a delivered interrupt.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub unsafe fn wait_for_interrupt() -> bool {
    executor_local::ordinary_local()
        .is_some_and(|local| unsafe { local.protection().wait_for_interrupt() })
}

pub use super::execution::terminal::{Console, Terminal};
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use super::executor::startup::minor::{Minor, StartError, Startup};

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use super::executor::local::ProcessorLocalStorage;
pub use super::executor::local::stack::Stack;

#[cfg(limen_handoff = "sbi")]
pub use super::description::riscv64::cpu::RiscvCpus;

#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use super::execution::runtime::{
    UserExternalCapture, UserExternalError, UserExternalReturn, UserPlicCapture,
};

#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use super::execution::runtime::{UserTimerLease, UserTimerObservation, UserTimerStorage};

#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use super::execution::runtime::{
    UserDoorbell, UserIpiLease, UserIpiObservation, UserIpiStorage,
};

#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use super::execution::runtime::{
    PlicAperture, PlicService, UserPlicLease, UserPlicObservation, UserPlicResources,
    UserPlicStorage,
};
