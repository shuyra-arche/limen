//! Installed runtime entry, original capture and common return relation.

mod capture;
mod installation;
pub use capture::{Capture, Handler};
pub use capture::{Entry, Interrupt, PageFault};
pub use installation::{InstallError, RuntimeTrap};

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub(in crate::processor) mod integer_user;
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    PanicStack, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserReport,
    UserStart, UserTimedCapture, UserTimedReturn, UserTimerCapture, UserTimerError,
};
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    UserIpiCapture, UserIpiError, UserIpiReturn, UserSoftwareCapture,
};
pub(in crate::processor::execution) use capture::request_return;

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    UserExternalCapture, UserExternalError, UserExternalReturn, UserPlicCapture,
};

#[cfg(target_arch = "riscv64")]
pub(in crate::processor) use super::backend::runtime::NativeUserStep;
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{UserTimerLease, UserTimerObservation, UserTimerStorage};

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{UserDoorbell, UserIpiLease, UserIpiObservation, UserIpiStorage};

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    PlicAperture, PlicService, UserPlicLease, UserPlicObservation, UserPlicResources,
    UserPlicStorage,
};
