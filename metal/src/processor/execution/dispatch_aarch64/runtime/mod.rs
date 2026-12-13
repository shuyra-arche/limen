//! Non-nesting EL1h runtime IRQ.

mod capture;
mod installation;
mod material;
pub(in crate::processor) mod user;

pub(in crate::processor::execution) use capture::Native;
pub(in crate::processor::execution) use capture::dispatch;
pub(in crate::processor::execution) use capture::request_return;
pub(in crate::processor::execution) use material::Material;
