//! Native x86-64 interrupt mechanisms.

#[cfg(test)]
#[path = "../../tests/interrupt/admission.rs"]
mod admission;
pub mod apic;
pub mod ioapic;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod xapic;
