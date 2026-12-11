use super::super::registers;
use super::startup;
use crate::metal::processor::{
    description::x86_64::{
        cpu::{Error, ExtendedIdentity, IdentitySource, TopologyLeaf, legacy_apic_id},
        descriptor::Descriptor,
        status,
    },
    execution::x86_64::terminal::idt,
    treaty::entry::EntryControl,
};

/// The legacy initial ID used by the actual xAPIC profile. Startup separately
/// corroborates any available full-width identity before installing an Executor.
pub(crate) fn initial_identity() -> usize {
    unsafe { registers::chosen().firmware_identity() }.expect("x86_64 firmware identity")
}

fn topology(leaf: TopologyLeaf) -> Result<Option<ExtendedIdentity>, Error> {
    ExtendedIdentity::describe(IdentitySource::Topology {
        leaf,
        registers: (startup().cpuid)(leaf as u32),
    })
}

fn extended_identity(basic: [u32; 4]) -> Result<Option<ExtendedIdentity>, Error> {
    let [maximum, ebx, ecx, edx] = basic;
    let vendor = [ebx, edx, ecx];
    let amd = vendor == [0x6874_7541, 0x6974_6e65, 0x444d_4163]
        || vendor == [0x6f67_7948, 0x6e65_476e, 0x656e_6975];
    let cpuid = startup().cpuid;
    let extended = if amd { cpuid(0x8000_0000)[0] } else { 0 };

    if extended >= TopologyLeaf::Amd as u32
        && let Some(identity) = topology(TopologyLeaf::Amd)?
    {
        return Ok(Some(identity));
    }
    for leaf in [TopologyLeaf::VersionTwo, TopologyLeaf::Extended] {
        if maximum >= leaf as u32
            && let Some(identity) = topology(leaf)?
        {
            return Ok(Some(identity));
        }
    }
    if extended >= 0x8000_001e && cpuid(0x8000_0001)[2] & (1 << 22) != 0 {
        return ExtendedIdentity::describe(IdentitySource::AmdExtended(cpuid(0x8000_001e)));
    }
    Ok(None)
}

/// The installed legacy entry cannot claim a truncated full-width identity.
pub(in crate::metal::processor) fn matches_identity(processor: usize) -> bool {
    let cpuid = startup().cpuid;
    let basic = cpuid(0);
    if basic[0] < 1 {
        return false;
    }
    let initial = cpuid(1)[1];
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
        let idtr = (startup().idt)();
        Some(Entry {
            base: idtr.base,
            limit: idtr.limit,
        })
    }

    fn initial() -> Option<Self::Controls> {
        let (flags, cr0) = unsafe { (startup().flags_and_cr0)() };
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
    (startup().code)()
}

pub(in crate::metal::processor) fn current_gdt() -> Descriptor {
    (startup().gdt)()
}
