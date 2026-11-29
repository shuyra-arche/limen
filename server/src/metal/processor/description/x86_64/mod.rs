//! x86 processor identity, architectural features and machine status facts.

pub mod cpu;
#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
pub(in crate::metal) mod descriptor;
pub mod isa;

pub mod status;
