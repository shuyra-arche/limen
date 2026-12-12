//! RV64 supervisor translation and descriptor visibility operations.

use core::arch::asm;
use metal::memory::mmu::{
    native::{Maintenance, RootRegister},
    riscv64::{BootControls, BootHandoff, SUM, SupervisorTranslation},
};

pub struct Translation;

// These operations implement the admitted ASID-zero supervisor domain.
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

unsafe impl RootRegister for Translation {
    unsafe fn read() -> u64 {
        unsafe { read_context() }
    }
    unsafe fn install(next: u64) {
        unsafe { install_context(next) };
    }
}

unsafe impl SupervisorTranslation for Translation {
    unsafe fn boot_controls() -> BootControls {
        let (satp, status, stack, vector, pc);
        unsafe {
            asm!(
                "csrr {satp}, satp", "csrr {status}, sstatus", "mv {stack}, sp",
                "csrr {vector}, stvec", "auipc {pc}, 0",
                satp = out(reg) satp, status = out(reg) status, stack = out(reg) stack,
                vector = out(reg) vector, pc = out(reg) pc, options(nostack),
            )
        };
        BootControls {
            satp,
            status,
            stack,
            vector,
            pc,
        }
    }

    unsafe fn read_user_word(address: usize) -> u64 {
        let value;
        unsafe {
            asm!(
                "csrs sstatus, {sum}", "ld {value}, 0({address})", "csrc sstatus, {sum}",
                sum = in(reg) SUM, address = in(reg) address,
                value = out(reg) value, options(nostack),
            )
        };
        value
    }

    unsafe fn write_user_word(address: usize, value: u64) {
        unsafe {
            asm!(
                "csrs sstatus, {sum}", "sd {value}, 0({address})", "csrc sstatus, {sum}",
                sum = in(reg) SUM, address = in(reg) address,
                value = in(reg) value, options(nostack),
            )
        };
    }

    unsafe fn enter(handoff: BootHandoff) {
        unsafe {
            asm!(
                "fence rw, rw",
                "fence.i", "sfence.vma zero, zero", "csrw satp, a0",
                "sfence.vma zero, zero", "csrr t0, satp",
                "beq t0, a0, 2f", "beqz t0, 4f",
                // An unexpected non-Bare register never returns ownership.
                "3: wfi", "j 3b",
                "2: jr {entry}", "4:",
                in("a0") handoff.satp, in("a1") handoff.stack,
                in("a2") handoff.vector, in("a3") handoff.load,
                in("a4") handoff.description, in("a5") handoff.first_word,
                in("a6") handoff.arguments[0], in("a7") handoff.arguments[1],
                entry = in(reg) handoff.entry, out("t0") _, options(nostack),
            )
        };
    }
}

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
