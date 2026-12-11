//! Non-nesting EL1h runtime IRQ.

mod capture;
mod installation;
mod material;
pub(in crate::metal::processor) mod user;

pub(in crate::metal::processor::execution) use capture::Native;
pub(in crate::metal::processor::execution) use capture::dispatch;
pub(in crate::metal::processor) use capture::request_return;
pub(in crate::metal::processor::execution) use material::Material;
