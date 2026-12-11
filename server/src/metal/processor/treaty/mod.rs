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
#[doc(hidden)]
pub use metal::processor::local::RegisterSet;

/// Define the immutable processor register operations of one linked Image.
#[cfg(limen_target)]
#[macro_export]
macro_rules! limen_processor_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_PROCESSOR_REGISTERS: $crate::metal::processor::treaty::RegisterSet =
            $crate::metal::processor::treaty::RegisterSet::new::<$registers>();
    };
}

#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use super::execution::riscv64::terminal::configure as riscv_terminal;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use super::executor::riscv64::configure as riscv_startup;

#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use super::executor::x86_64::configure as x86_startup;
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal::processor::entry::x86_64::StartupSet as X86StartupSet;

/// Select the native long-mode major and SIPI entry for the original Image.
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[macro_export]
macro_rules! limen_x86_startup {
    ($startup:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_STARTUP: $crate::metal::processor::treaty::X86StartupSet =
            $crate::metal::processor::treaty::x86_startup::<$startup>();
    };
}

#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use super::execution::x86_64::terminal::configure as x86_terminal;
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal::processor::entry::x86_64::TerminalSet as X86TerminalSet;

/// Select the native long-mode terminal for the original emergency stack.
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[macro_export]
macro_rules! limen_x86_terminal {
    ($terminal:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_TERMINAL: $crate::metal::processor::treaty::X86TerminalSet =
            $crate::metal::processor::treaty::x86_terminal::<$terminal>();
    };
}

#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use super::execution::x86_64::configure as x86_execution;
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal::processor::execution::x86_64::ExecutionSet as X86ExecutionSet;

/// Select the native Win64, IST and User execution operations for the Image.
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[macro_export]
macro_rules! limen_x86_execution {
    ($execution:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_EXECUTION: $crate::metal::processor::treaty::X86ExecutionSet =
            $crate::metal::processor::treaty::x86_execution::<$execution>();
    };
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
#[doc(hidden)]
pub use super::execution::riscv64::configure as riscv_execution;
#[cfg(all(limen_target, target_arch = "riscv64"))]
#[doc(hidden)]
pub use metal::processor::execution::riscv64::ExecutionSet as RiscvExecutionSet;

/// Select the native RV64 execution operations for the original Server Image.
#[cfg(all(limen_target, target_arch = "riscv64"))]
#[macro_export]
macro_rules! limen_riscv_execution {
    ($execution:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_EXECUTION: $crate::metal::processor::treaty::RiscvExecutionSet =
            $crate::metal::processor::treaty::riscv_execution::<$execution>();
    };
}

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use super::executor::aarch64::LaunchLayout as ArmLaunchLayout;
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::processor::entry::arm::StartupSet as ArmStartupSet;

/// Choose the native EL1 startup of this Image's original launch material.
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_arm_startup {
    ($startup:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_STARTUP: $crate::metal::processor::treaty::ArmStartupSet =
            $crate::metal::processor::treaty::ArmStartupSet::new::<
                $crate::metal::processor::treaty::ArmLaunchLayout,
                $startup,
            >();
    };
}

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use super::execution::aarch64::terminal::configure as arm_terminal;
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::processor::entry::arm::terminal::TerminalSet as ArmTerminalSet;

/// Select the native EL1 terminal entry for the original emergency stack.
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_arm_terminal {
    ($terminal:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_TERMINAL: $crate::metal::processor::treaty::ArmTerminalSet =
            $crate::metal::processor::treaty::arm_terminal::<$terminal>();
    };
}

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use super::execution::aarch64::configure as arm_execution;
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::processor::execution::arm::ExecutionSet as ArmExecutionSet;

/// Select the native AAPCS64 continuation and IRQ entry for this Image.
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_arm_execution {
    ($execution:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_EXECUTION: $crate::metal::processor::treaty::ArmExecutionSet =
            $crate::metal::processor::treaty::arm_execution::<$execution>();
    };
}

#[cfg(limen_target)]
pub(in crate::metal::processor) mod entry;
pub mod extension;
#[cfg(any(limen_target, test))]
pub(in crate::metal::processor) use metal::processor::local;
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

pub use metal::processor::ProcessorId;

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

/// Wait through the hardware profile of the current ordinary entry.
///
/// # Safety
/// The caller retains the admitted wake route, has masked local dispatch and
/// holds no borrow reachable by a delivered interrupt.
#[cfg(limen_target)]
pub(in crate::metal) unsafe fn wait_for_interrupt() -> bool {
    executor_local::ordinary_local()
        .is_some_and(|local| unsafe { local.protection().wait_for_interrupt() })
}

pub use super::execution::terminal::{Console, Terminal};
#[cfg(limen_target)]
pub use super::executor::startup::minor::{Minor, StartError, Startup};

#[cfg(limen_target)]
pub use super::executor::local::{ProcessorLocalStorage, stack::Stack};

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
