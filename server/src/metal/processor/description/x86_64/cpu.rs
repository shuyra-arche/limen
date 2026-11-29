//! Physical identity fields used by the admitted legacy xAPIC startup.

pub(in crate::metal::processor) const INITIAL_APIC_SHIFT: u32 = 24;

/// Interpret CPUID.1.EBX's initial eight-bit APIC ID. This value alone
/// does not establish a live Processor or qualify x2APIC topology.
pub const fn initial_apic_id(ebx: u32) -> u8 {
    (ebx >> INITIAL_APIC_SHIFT) as u8
}
