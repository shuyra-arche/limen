//! Native x86-64 interrupt mechanisms.

pub mod ioapic;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod xapic;
