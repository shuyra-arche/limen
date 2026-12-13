use super::startup;
use crate::processor::{
    description::x86_64::status, entry::x86_64::Descriptor, execution::backend::terminal::idt,
    treaty::entry::EntryControl,
};

pub(in crate::processor) fn matches_identity(processor: usize) -> bool {
    (startup().matches_identity)(processor)
}

/// Actual interrupt descriptor table control in ring zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Entry {
    pub(crate) base: usize,
    pub(crate) limit: u16,
}

/// The selected native entry-control implementation.
pub(in crate::processor) struct Native;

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

pub(in crate::processor) fn current_code() -> u16 {
    (startup().code)()
}

pub(in crate::processor) fn current_gdt() -> Descriptor {
    (startup().gdt)()
}
