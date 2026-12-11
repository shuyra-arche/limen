use super::super::registers;
use crate::metal::processor::{
    description::x86_64::{
        cpu::{Error, ExtendedIdentity, IdentitySource, TopologyLeaf, legacy_apic_id},
        descriptor::Descriptor,
        status,
    },
    execution::x86_64::terminal::idt,
    treaty::entry::EntryControl,
};
use core::arch::{
    asm,
    x86_64::{__cpuid, __cpuid_count, CpuidResult},
};

/// The legacy initial ID used by the actual xAPIC profile. Startup separately
/// corroborates any available full-width identity before installing an Executor.
pub(crate) fn initial_identity() -> usize {
    unsafe { registers::chosen().firmware_identity() }.expect("x86_64 firmware identity")
}

fn registers(result: CpuidResult) -> [u32; 4] {
    [result.eax, result.ebx, result.ecx, result.edx]
}

fn topology(leaf: TopologyLeaf) -> Result<Option<ExtendedIdentity>, Error> {
    ExtendedIdentity::describe(IdentitySource::Topology {
        leaf,
        registers: registers(__cpuid_count(leaf as u32, 0)),
    })
}

fn extended_identity(basic: CpuidResult) -> Result<Option<ExtendedIdentity>, Error> {
    let vendor = [basic.ebx, basic.edx, basic.ecx];
    let amd = vendor == [0x6874_7541, 0x6974_6e65, 0x444d_4163]
        || vendor == [0x6f67_7948, 0x6e65_476e, 0x656e_6975];
    let extended = if amd { __cpuid(0x8000_0000).eax } else { 0 };

    if extended >= TopologyLeaf::Amd as u32
        && let Some(identity) = topology(TopologyLeaf::Amd)?
    {
        return Ok(Some(identity));
    }
    for leaf in [TopologyLeaf::VersionTwo, TopologyLeaf::Extended] {
        if basic.eax >= leaf as u32
            && let Some(identity) = topology(leaf)?
        {
            return Ok(Some(identity));
        }
    }
    if extended >= 0x8000_001e && __cpuid(0x8000_0001).ecx & (1 << 22) != 0 {
        return ExtendedIdentity::describe(IdentitySource::AmdExtended(registers(__cpuid(
            0x8000_001e,
        ))));
    }
    Ok(None)
}

/// The installed legacy entry cannot claim a truncated full-width identity.
pub(in crate::metal::processor) fn matches_identity(processor: usize) -> bool {
    let basic = __cpuid(0);
    if basic.eax < 1 {
        return false;
    }
    let initial = __cpuid(1).ebx;
    extended_identity(basic)
        .ok()
        .and_then(|extended| legacy_apic_id(initial, extended))
        .is_some_and(|identity| usize::from(identity) == processor)
}

/// Actual interrupt descriptor table control in ring zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::metal) struct Entry {
    pub(in crate::metal) base: usize,
    pub(in crate::metal) limit: u16,
}

/// The selected native entry-control implementation.
pub(in crate::metal::processor) struct Native;

// The entry readback and initial requirements describe the actual native profile.
unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        let cs = current_code();
        if !status::CodeSelector::from_bits(cs).ring_zero() {
            return None;
        }
        let mut idtr = Descriptor { limit: 0, base: 0 };
        unsafe { asm!("sidt [{}]", in(reg) &mut idtr, options(nostack, preserves_flags)) };
        Some(Entry {
            base: idtr.base,
            limit: idtr.limit,
        })
    }

    fn initial() -> Option<Self::Controls> {
        let (flags, cr0): (usize, usize);
        unsafe {
            asm!("pushfq", "pop {}", "mov {}, cr0", out(reg) flags, out(reg) cr0);
        }
        if !status::Cr0::from_bits(cr0).paging()
            || !status::Flags::from_bits(flags).interrupts_masked()
        {
            return None;
        }
        let descriptor = idt();
        Some(Entry {
            base: descriptor.base,
            limit: descriptor.limit,
        })
    }
}

pub(in crate::metal::processor) fn current_code() -> u16 {
    let code: u16;
    unsafe { asm!("mov {:x}, cs", out(reg) code, options(nostack, nomem, preserves_flags)) };
    code
}

pub(in crate::metal::processor) fn current_gdt() -> Descriptor {
    let mut descriptor = Descriptor { base: 0, limit: 0 };
    unsafe { asm!("sgdt [{}]", in(reg) &mut descriptor, options(nostack, preserves_flags)) };
    descriptor
}
