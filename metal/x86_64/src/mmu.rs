//! Descriptor visibility and untagged local translation operations.

use core::{
    arch::{asm, x86_64::__cpuid},
    sync::atomic::{Ordering, compiler_fence},
};

/// Order descriptor writes before subsequent publication.
#[inline]
pub fn order_table() {
    unsafe { asm!("mfence", options(nostack, preserves_flags)) };
}

/// # Safety
/// The executing processor has an admitted non-global, untagged context.
/// The caller controls its edits and retains the original table tree.
#[inline]
pub unsafe fn synchronize_tree() {
    unsafe {
        asm!(
            "mfence", "mov {root}, cr3", "mov cr3, {root}", "mfence",
            root = out(reg) _, options(nostack, preserves_flags)
        );
    }
}

/// Serialize instruction fetches on the executing processor.
#[inline]
pub fn synchronize_instructions() {
    compiler_fence(Ordering::SeqCst);
    let _ = __cpuid(0);
    compiler_fence(Ordering::SeqCst);
}

/// # Safety
/// The address belongs to the admitted local translation context. The
/// original table and any affected backing remain retained.
#[inline]
pub unsafe fn synchronize_leaf(address: u64) {
    unsafe {
        asm!("mfence", "invlpg [{address}]", "mfence",
            address = in(reg) address, options(nostack, preserves_flags));
    }
}

/// # Safety
/// The caller owns CR3 and has qualified the new root while retaining both
/// original and successor page-table backing.
#[inline]
pub unsafe fn install_root(root: usize) {
    unsafe { asm!("mov cr3, {next}", next = in(reg) root, options(nostack, preserves_flags)) };
}
