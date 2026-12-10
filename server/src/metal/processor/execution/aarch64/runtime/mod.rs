//! Non-nesting EL1h runtime IRQ.

#[cfg(any(target_feature = "sve", target_feature = "sme"))]
compile_error!("AArch64 runtime IRQ currently requires base FP/SIMD");

mod capture;
mod installation;
mod material;
pub(in crate::metal::processor) mod user;

pub(in crate::metal::processor::execution) use capture::Native;
pub(in crate::metal::processor) use capture::request_return;
pub(in crate::metal::processor::execution) use material::Material;
