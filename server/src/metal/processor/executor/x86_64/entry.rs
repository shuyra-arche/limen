use crate::metal::processor::{
    description::x86_64::{cpu::initial_apic_id, status},
    execution::terminal::x86_64::idt,
    treaty::entry::EntryControl,
};
use core::arch::{asm, x86_64::__cpuid};

pub(crate) fn boot_identity() -> usize {
    usize::from(initial_apic_id(__cpuid(1).ebx))
}

/// Actual interrupt descriptor table control in ring zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::metal) struct Entry {
    pub(in crate::metal) base: usize,
    pub(in crate::metal) limit: u16,
}

/// The machine's packed descriptor-table register layout (GDTR/IDTR).
#[repr(C, packed)]
pub(in crate::metal) struct Descriptor {
    pub(in crate::metal) limit: u16,
    pub(in crate::metal) base: usize,
}

/// The selected native entry-control implementation.
pub(in crate::metal::processor) struct Native;

// The entry readback and initial requirements describe the actual native profile.
unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        let cs: u16;
        unsafe { asm!("mov {:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags)) };
        if !status::kernel_selector(cs) {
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
        if !status::paging(cr0) || !status::interrupts_masked(flags) {
            return None;
        }
        let descriptor = idt();
        Some(Entry {
            base: descriptor.base,
            limit: descriptor.limit,
        })
    }
}
