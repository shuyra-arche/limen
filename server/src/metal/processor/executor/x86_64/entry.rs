use crate::metal::processor::{
    description::x86_64::status,
    execution::terminal::{trap as diagnostic, x86_64::idt},
    executor::local,
};
use core::arch::{asm, x86_64::__cpuid};

pub(in crate::metal::processor::executor) fn verify() -> Option<local::Entry> {
    let (flags, cr0): (usize, usize);
    unsafe {
        asm!("pushfq", "pop {}", "mov {}, cr0", out(reg) flags, out(reg) cr0);
    }
    if !status::paging(cr0) || !status::interrupts_masked(flags) {
        return None;
    }
    let descriptor = idt();
    local::Entry::admit(
        Entry {
            base: descriptor.base,
            limit: descriptor.limit,
        },
        diagnostic::stack_range(),
    )
}

pub(crate) fn boot_identity() -> usize {
    (__cpuid(1).ebx >> 24) as usize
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

pub(in crate::metal) fn entry() -> Option<Entry> {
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
