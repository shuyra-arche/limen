//! Descriptor visibility and untagged local translation operations.

use core::{
    arch::{asm, x86_64::__cpuid},
    sync::atomic::{Ordering, compiler_fence},
};
use metal::memory::mmu::{
    native::{Maintenance, RootRegister},
    x86_64::{Controls, LongModeTranslation, PhysicalFeatures},
};

pub struct Translation;

use crate::mmu::description::{Qualify, X86Mmu};
use metal::memory::mmu::internal::x86_64::{context::Controls as Snapshot, format::Format};
use metal::model::PhysicalAddress;
unsafe impl LongModeTranslation for Translation {
    fn untagged(controls: Snapshot) -> bool {
        super::description::four_level_untagged(controls)
    }
    fn root(controls: Snapshot) -> PhysicalAddress {
        PhysicalAddress::new(controls.cr3 as u64)
    }
    fn with_root(format: Format, controls: Snapshot, root: PhysicalAddress) -> Option<Snapshot> {
        (root.get().is_multiple_of(4096) && root.get() < 1 << format.physical_bits()).then_some(
            Snapshot {
                cr3: root.get() as usize,
                ..controls
            },
        )
    }
    fn qualify(controls: Snapshot, features: PhysicalFeatures) -> Option<Format> {
        controls.format(X86Mmu::describe(features.address_size, features.extended))
    }
    unsafe fn controls() -> Controls {
        const EFER: u32 = 0xc000_0080;
        const PAT: u32 = 0x277;
        let (cr0, cr3, cr4);
        unsafe {
            asm!(
                "mov {}, cr0", "mov {}, cr3", "mov {}, cr4",
                out(reg) cr0, out(reg) cr3, out(reg) cr4, options(nostack, nomem),
            )
        };
        let efer = unsafe { read_msr(EFER) };
        let pat = (__cpuid(0).eax >= 1 && __cpuid(1).edx & (1 << 16) != 0)
            .then(|| unsafe { read_msr(PAT) });
        Controls {
            cr0,
            cr3,
            cr4,
            efer,
            pat,
        }
    }

    fn flags() -> usize {
        crate::processor::flags()
    }

    fn features() -> Option<PhysicalFeatures> {
        (__cpuid(0x8000_0000).eax >= 0x8000_0008).then(|| PhysicalFeatures {
            address_size: __cpuid(0x8000_0008).eax,
            extended: __cpuid(0x8000_0001).edx,
        })
    }
}

unsafe fn read_msr(index: u32) -> u64 {
    let (low, high): (u32, u32);
    unsafe {
        asm!(
            "rdmsr", in("ecx") index, out("eax") low, out("edx") high, options(nostack, nomem),
        )
    };
    u64::from(high) << 32 | u64::from(low)
}

// These operations are confined to the admitted untagged, non-global context.
unsafe impl Maintenance for Translation {
    unsafe fn order_table() {
        order_table();
    }
    unsafe fn synchronize_tree() {
        unsafe { synchronize_tree() };
    }
    unsafe fn synchronize_instructions() {
        synchronize_instructions();
    }
    unsafe fn synchronize_leaf(address: u64) {
        unsafe { synchronize_leaf(address) };
    }
}

unsafe impl RootRegister for Translation {
    unsafe fn read() -> u64 {
        let root;
        unsafe { asm!("mov {}, cr3", out(reg) root, options(nostack, nomem, preserves_flags)) };
        root
    }

    unsafe fn install(next: u64) {
        unsafe { install_root(next as usize) };
    }
}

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
