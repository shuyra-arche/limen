//! Descriptor visibility and EL1 translation invalidation.

mod registers;
use core::arch::asm;
use metal::memory::mmu::native::Maintenance;

pub struct Translation;

// These operations cover the admitted Inner Shareable EL1 domain.
unsafe impl Maintenance for Translation {
    unsafe fn order_table() {
        order_table();
    }
    unsafe fn synchronize_tree() {
        unsafe { synchronize_tree() };
    }
    unsafe fn synchronize_instructions() {
        unsafe { synchronize_instructions() };
    }
    unsafe fn synchronize_leaf(address: u64) {
        unsafe { synchronize_leaf(address) };
    }
}

/// Order descriptor writes before subsequent Inner Shareable publication.
#[inline]
pub fn order_table() {
    unsafe { asm!("dsb ishst", options(nostack, preserves_flags)) };
}

/// # Safety
/// The caller controls stage-one translation edits and keeps affected trees
/// retained throughout invalidation in the admitted Inner Shareable domain.
#[inline]
pub unsafe fn synchronize_tree() {
    unsafe {
        asm!(
            "dsb ishst",
            "tlbi vmalle1is",
            "dsb ish",
            "isb",
            options(nostack, preserves_flags)
        );
    }
}

/// # Safety
/// EL1 instruction-cache maintenance is admitted on the executing processor.
#[inline]
pub unsafe fn synchronize_instructions() {
    unsafe { asm!("dsb ish", "ic iallu", "dsb ish", "isb", options(nostack)) };
}

/// # Safety
/// The address belongs to the admitted EL1 translation domain. The original
/// table and any affected backing remain retained during invalidation.
#[inline]
pub unsafe fn synchronize_leaf(address: u64) {
    let operand = (address >> 12) & ((1u64 << 44) - 1);
    unsafe {
        asm!("dsb ish", "tlbi vaae1is, {operand}", "dsb ish", "isb",
            operand = in(reg) operand, options(nostack, preserves_flags));
    }
}
