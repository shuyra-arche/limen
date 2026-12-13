//! Native AArch64 interrupt mechanisms.

#[cfg(test)]
#[path = "../../tests/interrupt/admission.rs"]
mod admission;
#[cfg(test)]
#[path = "../../tests/interrupt/arm.rs"]
mod arm;
pub mod gic;
pub mod internal;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub use internal::timer::registers as timer;
