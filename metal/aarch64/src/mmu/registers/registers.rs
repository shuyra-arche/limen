//! EL1 translation register replacement in the admitted walk.

use core::arch::{asm, global_asm};
use metal::memory::mmu::arm::{El1Controls, El1Registers, Walk};

use super::Translation;

use crate::mmu::description::{Aarch64Mmu, Qualify};
use metal::memory::mmu::internal::aarch64::{
    context::Controls as Snapshot,
    format::{Format, Root},
};
unsafe impl El1Registers for Translation {
    fn qualify(controls: Snapshot, root: Root, features: u64) -> Option<Format> {
        controls.format(root, Aarch64Mmu::describe(features))
    }
    unsafe fn controls() -> El1Controls {
        let (mair, tcr, ttbr0, ttbr1, sctlr);
        unsafe {
            asm!("mrs {}, mair_el1", "mrs {}, tcr_el1", "mrs {}, ttbr0_el1", "mrs {}, ttbr1_el1",
            "mrs {}, sctlr_el1", out(reg) mair, out(reg) tcr, out(reg) ttbr0, out(reg) ttbr1,
            out(reg) sctlr, options(nostack, nomem, preserves_flags));
        }
        El1Controls {
            mair,
            tcr,
            ttbr0,
            ttbr1,
            sctlr,
        }
    }

    unsafe fn features() -> u64 {
        let features;
        unsafe {
            asm!("mrs {}, ID_AA64MMFR0_EL1", out(reg) features, options(nostack, nomem, preserves_flags));
        }
        features
    }

    unsafe fn replace(walk: Walk, tcr: u64, root: u64) {
        let disable_walk = match walk {
            Walk::Lower => 1 << 7,
            Walk::Upper => 1 << 23,
        };
        let disabled = tcr | disable_walk;
        unsafe {
            asm!("msr tcr_el1, {}", "isb", "dsb ishst", "tlbi vmalle1is", "dsb ish", "isb",
            in(reg) disabled, options(nostack, preserves_flags));
            match walk {
                Walk::Lower => {
                    asm!("msr ttbr0_el1, {}", in(reg) root, options(nostack, preserves_flags))
                }
                Walk::Upper => {
                    asm!("msr ttbr1_el1, {}", in(reg) root, options(nostack, preserves_flags))
                }
            }
            asm!("isb", "msr tcr_el1, {}", "isb", in(reg) tcr, options(nostack, preserves_flags));
        }
    }

    fn boot_lower_code() -> &'static [u8] {
        unsafe extern "C" {
            static limen_boot_lower_start: u8;
            static limen_boot_lower_end: u8;
        }
        let start = &raw const limen_boot_lower_start;
        let end = (&raw const limen_boot_lower_end).addr();
        unsafe { core::slice::from_raw_parts(start, end - start.addr()) }
    }
}

global_asm!(
    r#"
    .text
    .p2align 2
    .globl limen_boot_lower_start
limen_boot_lower_start:
    mov x9, sp
    mrs x10, vbar_el1
    mov sp, x2
    stp x9, x10, [sp, #-16]!
    msr vbar_el1, x3
    isb
    orr x11, x0, #0x80
    dsb ishst
    msr tcr_el1, x11
    isb
    tlbi vmalle1is
    dsb ish
    isb
    msr ttbr0_el1, x1
    isb
    ldp x9, x10, [sp], #16
    msr tcr_el1, x0
    isb
    msr vbar_el1, x10
    isb
    mov sp, x9
    ret
    .globl limen_boot_lower_end
limen_boot_lower_end:
"#
);
