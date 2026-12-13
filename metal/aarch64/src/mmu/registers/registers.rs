//! EL1 translation register replacement in the admitted walk.

use core::arch::{asm, global_asm};
use metal::memory::mmu::arm::{El1Controls, El1Registers, LowerPath};

use super::Translation;

use crate::mmu::description::{Aarch64Mmu, Qualify};
use metal::memory::mmu::internal::aarch64::{
    context::Controls as Snapshot,
    format::{Format, Root},
};
const LOWER_SIZE: u64 = 0x3f;
const LOWER_WALK_DISABLED: u64 = 1 << 7;
const UPPER_WALK_DISABLED: u64 = 1 << 23;
// The upper root may configure only T1SZ, EPD1, walk cache/shareability
// and TG1. In particular ASID selection and all lower controls stay exact.
const UPPER_WALK_FIELDS: u64 = 0xffbf << 16;
const UPPER_48BIT_WALK: u64 = 0xb510 << 16;

use metal::model::PhysicalAddress;
unsafe impl El1Registers for Translation {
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

impl Translation {
    pub(in crate::mmu) fn untagged(controls: Snapshot) -> bool {
        controls.ttbr0 >> 48 == 0
    }

    pub(in crate::mmu) fn root(selected: Root, controls: Snapshot) -> PhysicalAddress {
        PhysicalAddress::new(match selected {
            Root::Lower => controls.ttbr0,
            Root::Upper => controls.ttbr1,
        })
    }

    pub(in crate::mmu) fn with_root(
        format: Format,
        mut controls: Snapshot,
        root: PhysicalAddress,
        enabled: Option<u64>,
    ) -> Option<Snapshot> {
        if !root.get().is_multiple_of(4096) || root.get() >= 1 << format.physical_bits() {
            return None;
        }
        if let Some(tcr) = enabled {
            if format.root() == Root::Lower && root == Self::root(Root::Lower, controls) {
                return Some(controls);
            }
            if root.get() == 0 {
                return None;
            }
            controls.tcr = tcr;
        }
        match format.root() {
            Root::Lower => controls.ttbr0 = root.get(),
            Root::Upper => controls.ttbr1 = root.get(),
        }
        Some(controls)
    }

    pub(in crate::mmu) unsafe fn install_selected(
        selected: Root,
        next: Snapshot,
        path: Option<LowerPath>,
    ) {
        if let Some(path) = path {
            unsafe { Self::switch_lower(path, next.tcr, next.ttbr0) };
            return;
        }
        unsafe { Self::replace(selected, next.tcr, Self::root(selected, next).get()) };
    }

    pub(in crate::mmu) fn inactive_upper(original: Snapshot) -> Option<u64> {
        if original.ttbr1 != 0
            || original.tcr & UPPER_WALK_DISABLED == 0
            || original.tcr & LOWER_WALK_DISABLED != 0
            || original.ttbr0 >> 48 != 0
        {
            return None;
        }
        let enabled = (original.tcr & !UPPER_WALK_FIELDS) | UPPER_48BIT_WALK;
        Some(enabled)
    }

    pub(in crate::mmu) fn active_upper(original: Snapshot) -> bool {
        if original.ttbr0 >> 48 != 0
            || original.ttbr1 == 0
            || original.tcr & (LOWER_WALK_DISABLED | UPPER_WALK_DISABLED) != 0
        {
            return false;
        }
        true
    }

    pub(in crate::mmu) fn boot_lower(
        original: Snapshot,
        upper: Format,
        path: LowerPath,
    ) -> Option<u64> {
        let LowerPath {
            entry,
            stack_top,
            vector,
        } = path;
        let stable_address =
            |address: usize| upper.is_canonical(metal::model::InternalAddress::new(address as u64));
        if original.ttbr0 == 0
            || original.ttbr0 >> 48 != 0
            || original.ttbr1 == 0
            || original.ttbr1 >> 48 != 0
            || original.tcr & (LOWER_WALK_DISABLED | UPPER_WALK_DISABLED) != 0
            || !(16..=24).contains(&(original.tcr & LOWER_SIZE))
            || !stable_address(entry)
            || !entry.is_multiple_of(4)
            || !stable_address(stack_top)
            || !stack_top.is_multiple_of(16)
            || !stable_address(vector)
            || !vector.is_multiple_of(2048)
        {
            return None;
        }
        let enabled = (original.tcr & !LOWER_SIZE) | 16;
        Some(enabled)
    }

    pub(in crate::mmu) fn qualify(controls: Snapshot, root: Root, features: u64) -> Option<Format> {
        controls.format(root, Aarch64Mmu::describe(features))
    }

    pub(in crate::mmu) unsafe fn features() -> u64 {
        let features;
        unsafe {
            asm!("mrs {}, ID_AA64MMFR0_EL1", out(reg) features, options(nostack, nomem, preserves_flags));
        }
        features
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

impl Translation {
    unsafe fn replace(walk: Root, tcr: u64, root: u64) {
        let disable_walk = match walk {
            Root::Lower => LOWER_WALK_DISABLED,
            Root::Upper => UPPER_WALK_DISABLED,
        };
        let disabled = tcr | disable_walk;
        unsafe {
            asm!("msr tcr_el1, {}", "isb", "dsb ishst", "tlbi vmalle1is", "dsb ish", "isb",
            in(reg) disabled, options(nostack, preserves_flags));
            match walk {
                Root::Lower => {
                    asm!("msr ttbr0_el1, {}", in(reg) root, options(nostack, preserves_flags))
                }
                Root::Upper => {
                    asm!("msr ttbr1_el1, {}", in(reg) root, options(nostack, preserves_flags))
                }
            }
            asm!("isb", "msr tcr_el1, {}", "isb", in(reg) tcr, options(nostack, preserves_flags));
        }
    }
    unsafe fn switch_lower(path: LowerPath, tcr: u64, root: u64) {
        let transfer: unsafe extern "C" fn(u64, u64, usize, usize) =
            unsafe { core::mem::transmute(path.entry) };
        unsafe { transfer(tcr, root, path.stack_top, path.vector) };
    }
}
