#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use internal::Supervisor;
#[cfg(test)]
#[path = "../../tests/interrupt/admission.rs"]
mod admission;
pub mod description;
#[cfg(test)]
#[path = "../../tests/interrupt/description.rs"]
mod description_tests;
pub mod internal;
#[cfg(test)]
#[path = "../../tests/interrupt/riscv64.rs"]
mod riscv64;
pub use internal::{aclint, ipi, timer};
pub mod external;
pub use external::{aplic, plic};
