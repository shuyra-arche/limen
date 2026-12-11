//! RV64 supervisor translation and descriptor visibility operations.

use core::arch::asm;

/// # Safety
/// Supervisor translation CSR access is admitted for the executing hart.
#[inline]
pub unsafe fn read_context() -> u64 {
    let bits;
    unsafe { asm!("csrr {}, satp", out(reg) bits, options(nostack, nomem)) };
    bits
}

/// Order descriptor writes before subsequent publication.
#[inline]
pub fn order_table() {
    unsafe { asm!("fence rw, w", options(nostack)) };
}

/// # Safety
/// The caller controls translation edits and retains every affected tree.
#[inline]
pub unsafe fn synchronize_tree() {
    unsafe {
        asm!(
            "fence rw, rw",
            "sfence.vma x0, x0",
            "fence rw, rw",
            options(nostack)
        );
    }
}

/// Synchronize instruction fetches on the current hart.
///
/// # Safety
/// Zifencei is available to the executing hart.
#[inline]
pub unsafe fn synchronize_instructions() {
    unsafe { asm!("fence.i", options(nostack)) };
}

/// # Safety
/// The supplied address belongs to the admitted local translation domain.
/// The original table and any affected backing remain retained.
#[inline]
pub unsafe fn synchronize_leaf(address: u64) {
    unsafe {
        asm!("fence rw, rw", "sfence.vma {address}, x0", "fence rw, rw",
            address = in(reg) address, options(nostack));
    }
}

/// # Safety
/// The caller owns SATP, retains the original translation context and has
/// qualified the new Bare or ASID-zero context and its backing.
#[inline]
pub unsafe fn install_context(bits: u64) {
    unsafe {
        asm!("sfence.vma x0, x0", "csrw satp, {next}", "sfence.vma x0, x0",
            next = in(reg) bits, options(nostack));
    }
}
