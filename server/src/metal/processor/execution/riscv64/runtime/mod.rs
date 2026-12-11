//! Permanent supervisor runtime traps.

use metal::processor::execution::riscv64::Callbacks;

mod capture;
mod fault;
mod installation;
mod material;
mod panic_stack;

pub(in crate::metal::processor) use capture::request_return;
pub(in crate::metal::processor::execution) use capture::{Native, request_ipi_return};
pub(in crate::metal::processor::execution) use material::Material;
pub use material::Sources;
pub use panic_stack::PanicStack;

#[cfg(limen_firmware = "sbi")]
mod software;
#[cfg(limen_firmware = "sbi")]
pub use software::{UserIpiCapture, UserIpiError, UserIpiReturn, UserSoftwareCapture};

mod user;
pub use user::{
    UserCapture, UserContinuation, UserError, UserMemory, UserReport, UserStart, UserTimedCapture,
    UserTimedReturn, UserTimerCapture, UserTimerError,
};

mod external;
pub use external::{UserExternalCapture, UserExternalError, UserExternalReturn, UserPlicCapture};

mod appointment;
pub(in crate::metal::processor) use appointment::NativeUserStep;
pub use appointment::{UserTimerLease, UserTimerObservation, UserTimerStorage};

#[cfg(limen_firmware = "sbi")]
mod doorbell;
#[cfg(limen_firmware = "sbi")]
pub use doorbell::{UserDoorbell, UserIpiLease, UserIpiObservation, UserIpiStorage};

mod ext_appointment;
pub use ext_appointment::{
    PlicAperture, PlicService, UserPlicLease, UserPlicObservation, UserPlicResources,
    UserPlicStorage,
};

pub(super) const CALLBACKS: Callbacks = Callbacks {
    dispatch: capture::dispatch,
    capture_user: user::capture,
    panic_stack: panic_stack::select,
    suspend: super::extension::suspend,
};
