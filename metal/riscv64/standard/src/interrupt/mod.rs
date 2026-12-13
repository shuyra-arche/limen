#[cfg(all(target_arch = "riscv64", target_os = "none"))]
mod supervisor;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use supervisor::*;
pub mod aclint;
#[cfg(test)]
#[path = "../../tests/interrupt/admission.rs"]
mod admission;
pub mod aplic;
pub mod description;
#[cfg(test)]
#[path = "../../tests/interrupt/description.rs"]
mod description_tests;
pub mod ipi;
pub mod plic;
#[cfg(test)]
#[path = "../../tests/interrupt/riscv64.rs"]
mod riscv64;
pub mod timer;
