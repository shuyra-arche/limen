//! Permanent supervisor runtime traps.

mod capture;
mod installation;
mod material;

pub(in crate::metal::processor::execution) use capture::Native;
pub(in crate::metal::processor) use capture::request_return;
pub(in crate::metal::processor::execution) use material::Material;
pub use material::Sources;
