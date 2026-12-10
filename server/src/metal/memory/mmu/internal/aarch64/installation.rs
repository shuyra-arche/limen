//! Local root installation and native translation maintenance.

use crate::metal::memory::mmu::internal::{
    InternalFormat, native_installation::NativeInstallation,
};

use super::{
    context::Controls,
    description::Aarch64Mmu,
    format::{Format, Root},
};
use crate::metal::memory::mmu::treaty::{Context, LocalContext, SwitchError};
use crate::metal::processor::treaty::try_current_processor;
use core::{
    arch::{asm, global_asm},
    ptr::NonNull,
};
use limen_treaty::model::PhysicalAddress;

const LOWER_SIZE: u64 = 0x3f;
const LOWER_WALK_DISABLED: u64 = 1 << 7;
const UPPER_WALK_DISABLED: u64 = 1 << 23;
// The upper root may configure only T1SZ, EPD1, walk cache/shareability
// and TG1. In particular ASID selection and all lower controls stay exact.
const UPPER_WALK_FIELDS: u64 = 0xffbf << 16;
const UPPER_48BIT_WALK: u64 = 0xb510 << 16;

impl Controls {
    /// # Safety
    /// Execute on the intended PE with EL1 translation system register access.
    pub unsafe fn current() -> Self {
        let (mair, tcr, ttbr0, ttbr1, sctlr);
        unsafe {
            asm!("mrs {}, mair_el1", "mrs {}, tcr_el1", "mrs {}, ttbr0_el1", "mrs {}, ttbr1_el1",
                "mrs {}, sctlr_el1", out(reg) mair, out(reg) tcr, out(reg) ttbr0, out(reg) ttbr1,
                out(reg) sctlr, options(nostack, nomem, preserves_flags));
        }
        Self {
            mair,
            tcr,
            ttbr0,
            ttbr1,
            sctlr,
        }
    }

    /// # Safety
    /// Execute on the PE described by this snapshot with MMFR0 access.
    unsafe fn local_format(self, root: Root) -> Option<Format> {
        let features;
        unsafe {
            asm!("mrs {}, ID_AA64MMFR0_EL1", out(reg) features, options(nostack, nomem, preserves_flags));
        }
        self.format(root, Aarch64Mmu::describe(features))
    }
}

/// Bind this PE's selected EL1 stage-one root installation authority.
///
/// # Safety
/// The caller owns stage one in non-secure EL1, without active stage two
/// or extended descriptor interpretation. Keep that ownership, the
/// independently owned opposite root, and all affected table storage
/// live through actual retirement.
pub unsafe fn admit_root(
    processor: usize,
    selected: Root,
) -> Result<(LocalContext<'static>, Format), SwitchError> {
    NativeRoot::check(processor)?;
    let initial = unsafe { Controls::current() };
    let format = unsafe { initial.local_format(selected) }.ok_or(SwitchError::Scope)?;
    let native = NativeRoot { format, boot: None };
    let root = native.root(initial);
    if initial.ttbr0 >> 48 != 0 || native.with_root(initial, root).is_none() {
        return Err(SwitchError::Scope);
    }
    Ok((LocalContext::bind(processor, native, initial), format))
}

/// Admit the original disabled and empty upper walk without changing it.
///
/// # Safety
/// The caller owns non-secure EL1 stage one, with no active stage two or
/// extended descriptor interpretation. The independently retained lower
/// walk covers every live code, stack, handler and data access. No other
/// PE or live upper user depends on the disabled configuration, including
/// old cached translations. Keep this scope and the lower walk live
/// through installation and original hardware settlement.
pub unsafe fn admit_inactive_upper(
    processor: usize,
) -> Result<(LocalContext<'static>, Format), SwitchError> {
    NativeRoot::check(processor)?;
    let original = unsafe { Controls::current() };
    if original.ttbr1 != 0
        || original.tcr & UPPER_WALK_DISABLED == 0
        || original.tcr & LOWER_WALK_DISABLED != 0
        || original.ttbr0 >> 48 != 0
    {
        return Err(SwitchError::Scope);
    }
    let enabled = (original.tcr & !UPPER_WALK_FIELDS) | UPPER_48BIT_WALK;
    let candidate = Controls {
        tcr: enabled,
        ..original
    };
    let format = unsafe { candidate.local_format(Root::Upper) }.ok_or(SwitchError::Scope)?;
    let native = NativeRoot {
        format,
        boot: Some(Boot::InactiveUpper { original, enabled }),
    };
    Ok((LocalContext::bind(processor, native, original), format))
}

/// Admit the exact active boot upper root as predecessor of an owned tree.
///
/// # Safety
/// The caller owns EL1 stage one and both independent roots. The complete
/// native installation path (including the active stack and terminal
/// handler) must remain reachable through TTBR0 while the upper walk is
/// disabled. Keep that lower path and both upper trees through readback
/// and independent settlement. This does not grant authority over TTBR0.
pub unsafe fn admit_boot_upper(
    processor: usize,
    original: Controls,
) -> Result<(LocalContext<'static>, Format), SwitchError> {
    NativeRoot::check(processor)?;
    if unsafe { Controls::current() } != original {
        return Err(SwitchError::Current);
    }
    if original.ttbr0 >> 48 != 0
        || original.ttbr1 == 0
        || original.tcr & (LOWER_WALK_DISABLED | UPPER_WALK_DISABLED) != 0
    {
        return Err(SwitchError::Scope);
    }
    let format = unsafe { original.local_format(Root::Upper) }.ok_or(SwitchError::Scope)?;
    let native = NativeRoot {
        format,
        boot: Some(Boot::Upper { original }),
    };
    if native.with_root(original, native.root(original)) != Some(original) {
        return Err(SwitchError::Scope);
    }
    Ok((LocalContext::bind(processor, native, original), format))
}

/// The actual relocation-free instruction sequence for a trusted Lower
/// transition. Place it in stable executable Upper storage before admission.
pub fn boot_lower_code() -> &'static [u8] {
    unsafe extern "C" {
        static limen_boot_lower_start: u8;
        static limen_boot_lower_end: u8;
    }
    let start = &raw const limen_boot_lower_start;
    let end = (&raw const limen_boot_lower_end).addr();
    unsafe { core::slice::from_raw_parts(start, end - start.addr()) }
}

/// Admit the exact active boot Lower root with a separately retained Upper.
///
/// # Safety
/// The original owner controls this PE's translation registers and keeps the
/// independently owned Upper resident without edits or retirement. The
/// specified Upper mappings contain the exact immutable `boot_lower_code`,
/// a private live SP_EL1 stack and a terminal vector usable with the Lower
/// walk disabled. Old and new Lower trees retain the caller's complete
/// continuity after the walk is enabled. Keep both original owners and
/// exclude other PEs through settlement. This is not ordinary Upper access.
pub unsafe fn admit_boot_lower(
    processor: usize,
    original: Controls,
    entry: usize,
    stack_top: usize,
    vector: usize,
) -> Result<(LocalContext<'static>, Format), SwitchError> {
    NativeRoot::check(processor)?;
    if unsafe { Controls::current() } != original {
        return Err(SwitchError::Current);
    }
    let upper = unsafe { original.local_format(Root::Upper) }.ok_or(SwitchError::Scope)?;
    let stable_address = |address: usize| {
        upper.is_canonical(limen_treaty::model::InternalAddress::new(address as u64))
    };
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
        return Err(SwitchError::Scope);
    }
    let enabled = (original.tcr & !LOWER_SIZE) | 16;
    let format = unsafe {
        (Controls {
            tcr: enabled,
            ..original
        })
        .local_format(Root::Lower)
    }
    .ok_or(SwitchError::Scope)?;
    // This is an observation through the caller's actual retained Upper
    // code mapping, not authority to change it.
    let code = boot_lower_code();
    let placed = core::ptr::with_exposed_provenance::<u8>(entry);
    if !code
        .iter()
        .enumerate()
        .all(|(index, byte)| (unsafe { placed.add(index).read_volatile() }) == *byte)
    {
        return Err(SwitchError::Scope);
    }
    let path = LowerPath {
        entry,
        stack_top,
        vector,
    };
    let native = NativeRoot {
        format,
        boot: Some(Boot::Lower {
            original,
            enabled,
            path,
        }),
    };
    Ok((LocalContext::bind(processor, native, original), format))
}

#[derive(Clone, Copy)]
struct LowerPath {
    entry: usize,
    stack_top: usize,
    vector: usize,
}

enum Boot {
    InactiveUpper {
        original: Controls,
        enabled: u64,
    },
    Upper {
        original: Controls,
    },
    Lower {
        original: Controls,
        enabled: u64,
        path: LowerPath,
    },
}

pub(in crate::metal::memory::mmu) struct NativeRoot {
    format: Format,
    boot: Option<Boot>,
}

impl NativeRoot {
    fn root(&self, controls: Controls) -> PhysicalAddress {
        PhysicalAddress::new(match self.format.root {
            Root::Lower => controls.ttbr0,
            Root::Upper => controls.ttbr1,
        })
    }

    fn with_root(&self, controls: Controls, root: PhysicalAddress) -> Option<Controls> {
        if !root.get().is_multiple_of(4096) || root.get() >= 1 << self.format.physical_bits {
            return None;
        }
        if let Some(Boot::InactiveUpper { original, enabled }) = &self.boot {
            return (root.get() != 0).then_some(Controls {
                ttbr1: root.get(),
                tcr: *enabled,
                ..*original
            });
        }
        if let Some(Boot::Lower {
            original, enabled, ..
        }) = &self.boot
        {
            if root == self.root(*original) {
                return Some(*original);
            }
            return (root.get() != 0).then_some(Controls {
                ttbr0: root.get(),
                tcr: *enabled,
                ..*original
            });
        }
        Some(match self.format.root {
            Root::Lower => Controls {
                ttbr0: root.get(),
                ..controls
            },
            Root::Upper => Controls {
                ttbr1: root.get(),
                ..controls
            },
        })
    }

    // This is distinct from the two directions admitted by Boot::Lower.
    // It uses its retained high path but never selects its predecessor.
    pub(in crate::metal::memory::mmu::internal) fn supports_owned_lower(
        &self,
        from: Controls,
        to: Controls,
    ) -> bool {
        let Some(Boot::Lower { original, .. }) = &self.boot else {
            return false;
        };
        let boot = self.root(*original);
        let from_root = self.root(from);
        let to_root = self.root(to);
        from_root != boot
            && to_root != boot
            && from_root != to_root
            && self.with_root(*original, from_root) == Some(from)
            && self.with_root(*original, to_root) == Some(to)
    }

    pub(in crate::metal::memory::mmu::internal) fn prepare_owned_lower(
        &self,
        current: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        if table != InternalFormat::Aarch64(self.format) {
            return None;
        }
        let next = self.with_root(current, root)?;
        self.supports_owned_lower(current, next).then_some(next)
    }
}

unsafe impl NativeInstallation for NativeRoot {
    type Controls = Controls;
    type Profile = Format;
    type Preparation = PhysicalAddress;

    fn check(processor: usize) -> Result<(), SwitchError> {
        if !crate::metal::processor::executor::aarch64::entry::masked_stack()
            || try_current_processor().is_none_or(|here| here.get() != processor)
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }

    fn profile(&self) -> Format {
        self.format
    }

    unsafe fn observe() -> Result<Controls, SwitchError> {
        Ok(unsafe { Controls::current() })
    }

    fn physical_root(&self, controls: Controls) -> Option<PhysicalAddress> {
        if matches!(&self.boot, Some(Boot::InactiveUpper { original, .. }) if controls == *original)
        {
            None
        } else {
            Some(self.root(controls))
        }
    }

    fn supports(&self, previous: Controls, requested: Controls) -> bool {
        if matches!(&self.boot, Some(Boot::InactiveUpper { original, .. }) if requested == *original)
        {
            return true;
        }
        if let Some(Boot::Lower { original, .. }) = &self.boot {
            return if previous == *original {
                self.with_root(previous, self.root(requested)) == Some(requested)
            } else {
                requested == *original
                    && self.with_root(*original, self.root(previous)) == Some(previous)
            };
        }
        self.with_root(previous, self.root(requested)) == Some(requested)
    }

    fn prepare(&self, previous: Controls, root: PhysicalAddress) -> Option<Controls> {
        let next = self.with_root(previous, root)?;
        self.supports(previous, next).then_some(next)
    }

    fn prepare_table(
        &self,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        let original = match self.boot.as_ref()? {
            Boot::InactiveUpper { original, .. } | Boot::Upper { original }
                if self.format.root() == Root::Upper =>
            {
                *original
            }
            Boot::Lower { original, .. } if self.format.root() == Root::Lower => *original,
            _ => return None,
        };
        if previous != original
            || root.get() == 0
            || root == self.root(original)
            || table != InternalFormat::Aarch64(self.format)
        {
            return None;
        }
        self.prepare(previous, root)
    }

    unsafe fn order_table(&self) {
        unsafe { asm!("dsb ishst", options(nostack, preserves_flags)) };
    }

    unsafe fn synchronize_tree(&self) {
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

    unsafe fn synchronize_instructions(&self) {
        unsafe { asm!("dsb ish", "ic iallu", "dsb ish", "isb", options(nostack)) };
    }

    unsafe fn synchronize_leaf(&self, address: limen_treaty::model::InternalAddress) {
        let operand = (address.get() >> 12) & ((1u64 << 44) - 1);
        unsafe {
            asm!("dsb ish", "tlbi vaae1is, {operand}", "dsb ish", "isb",
                operand = in(reg) operand, options(nostack, preserves_flags));
        }
    }

    unsafe fn install(&self, next: Controls) {
        if let Some(Boot::Lower { path, .. }) = &self.boot {
            let transfer: unsafe extern "C" fn(u64, u64, usize, usize) =
                unsafe { core::mem::transmute(path.entry) };
            unsafe { transfer(next.tcr, next.ttbr0, path.stack_top, path.vector) };
            return;
        }
        let disable_walk = match self.format.root {
            Root::Lower => LOWER_WALK_DISABLED,
            Root::Upper => UPPER_WALK_DISABLED,
        };
        let disabled = next.tcr | disable_walk;
        unsafe {
            asm!("msr tcr_el1, {}", "isb", "dsb ishst", "tlbi vmalle1is", "dsb ish", "isb",
                in(reg) disabled, options(nostack, preserves_flags));
            match self.format.root {
                Root::Lower => {
                    asm!("msr ttbr0_el1, {}", in(reg) next.ttbr0, options(nostack, preserves_flags))
                }
                Root::Upper => {
                    asm!("msr ttbr1_el1, {}", in(reg) next.ttbr1, options(nostack, preserves_flags))
                }
            }
            asm!("isb", "msr tcr_el1, {}", "isb", in(reg) next.tcr, options(nostack, preserves_flags));
        }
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

impl LocalContext<'_> {
    /// Read the single exact Lower slot shared from the actual predecessor.
    /// The trusted platform keeps its true identity mapping and descendants.
    pub(crate) unsafe fn boot_lower_branch(&self, root: NonNull<u64>) -> Result<u64, SwitchError> {
        let (native, previous) = self.confirmed_native()?;
        if !matches!(&native.boot, Some(Boot::Lower { original, .. }) if previous == *original)
            || root.addr().get() as u64 != previous.ttbr0
        {
            return Err(SwitchError::Scope);
        }
        let descriptor = unsafe { root.as_ptr().read_volatile() };
        let child = PhysicalAddress::new(descriptor & 0x0000_ffff_ffff_f000);
        if child.get() == 0
            || child.get() == previous.ttbr0
            || native.format.branch(child) != Some(descriptor)
        {
            return Err(SwitchError::Scope);
        }
        Ok(descriptor)
    }

    /// Qualify a retained root for the original native controls and format.
    ///
    /// # Safety
    /// The original owner supplies this exact live root and has checked
    /// access continuity, table visibility and the native scope conditions.
    pub unsafe fn prepare_root(&self, root: PhysicalAddress) -> Result<Context, SwitchError> {
        self.prepare_native(root)
    }
}

native_fixture! {
    #[cfg(target_arch = "aarch64")]
    #[path = "../../../../../../tests/metal/memory/mmu/aarch64/boot_lower_scope.rs"]
    mod verification;
}
