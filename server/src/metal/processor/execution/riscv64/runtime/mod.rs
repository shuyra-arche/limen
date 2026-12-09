//! Permanent supervisor runtime traps.

mod capture;
mod fault;
mod installation;
mod material;

pub(in crate::metal::processor) use capture::request_return;
pub(in crate::metal::processor::execution) use capture::{Native, request_ipi_return};
pub(in crate::metal::processor::execution) use material::Material;
pub use material::Sources;

mod user;
pub use user::{
    UserCapture, UserContinuation, UserError, UserMemory, UserReport, UserStart, UserTimedCapture,
    UserTimedReturn, UserTimerCapture, UserTimerError,
};
