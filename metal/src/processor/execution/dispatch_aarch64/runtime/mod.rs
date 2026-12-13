//! Non-nesting EL1h runtime IRQ.

mod capture;
mod installation;
mod material;
pub(in crate::processor) mod user;

pub(in crate::processor::execution) use capture::Source;
pub(in crate::processor::execution) use capture::dispatch;
pub(in crate::processor::execution) use material::Material;
