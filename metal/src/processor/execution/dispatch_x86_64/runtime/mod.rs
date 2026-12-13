//! Same-level x86_64 IRQ entry with independently supplied IST stacks.

#[cfg(target_feature = "avx")]
compile_error!("x86_64 runtime IRQ currently requires the base x87/SSE profile");

mod capture;
mod installation;
mod material;
pub(in crate::processor) mod user;

pub(in crate::processor::execution) use capture::Native;
pub(super) use capture::dispatch;
pub(in crate::processor::execution) use capture::request_return;
pub(in crate::processor::execution) use material::Material;
