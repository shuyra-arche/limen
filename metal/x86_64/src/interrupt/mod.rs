//! Native x86-64 interrupt mechanisms.

#[cfg(test)]
#[path = "../../tests/interrupt/admission.rs"]
mod admission;
pub mod internal;
pub use internal::apic;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub use internal::xapic;
pub mod external;
pub use external::ioapic;
