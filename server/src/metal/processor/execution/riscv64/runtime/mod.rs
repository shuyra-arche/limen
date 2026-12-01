//! Permanent supervisor runtime traps.

mod capture;
mod fault;
pub use fault::{PageFault, PageFaultCause, PageFaultReport};
mod installation;
mod material;

pub(in crate::metal::processor) use capture::request_return;
pub(in crate::metal::processor::execution) use capture::{Native, request_ipi_return};
pub(in crate::metal::processor::execution) use material::Material;
pub use material::Sources;
