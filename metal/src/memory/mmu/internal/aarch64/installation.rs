//! Admission inputs for the local control ABI. The selected image owns all native decisions.
use super::format::{Format, Root};
pub use super::{context::Controls, format::Format as Profile};
use crate::memory::mmu::{
    internal::control::Domain,
    treaty::{LocalContext, SwitchError},
};
use crate::{
    memory::mmu::{
        arm::{El1Controls, El1Operations, LowerPath},
        treaty::Context,
    },
    model::PhysicalAddress,
};
pub type Preparation = PhysicalAddress;
pub enum Admission {
    Root(Root),
    InactiveUpper,
    Upper(Controls),
    Lower(Controls, LowerPath),
}
pub enum Predecessor {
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

unsafe extern "Rust" {
    safe static LIMEN_ARM_TRANSLATION: El1Operations;
}

impl Controls {
    /// # Safety
    /// Execute on the intended PE with EL1 translation system register access.
    pub unsafe fn current() -> Self {
        let El1Controls {
            mair,
            tcr,
            ttbr0,
            ttbr1,
            sctlr,
        } = unsafe { (LIMEN_ARM_TRANSLATION.controls)() };
        Self {
            mair,
            tcr,
            ttbr0,
            ttbr1,
            sctlr,
        }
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
    unsafe { Domain::admit(processor, Admission::Root(selected)) }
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
    unsafe { Domain::admit(processor, Admission::InactiveUpper) }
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
    unsafe { Domain::admit(processor, Admission::Upper(original)) }
}

/// The actual relocation-free instruction sequence for a trusted Lower
/// transition. Place it in stable executable Upper storage before admission.
pub fn boot_lower_code() -> &'static [u8] {
    (LIMEN_ARM_TRANSLATION.boot_lower_code)()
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
    unsafe {
        Domain::admit(
            processor,
            Admission::Lower(
                original,
                LowerPath {
                    entry,
                    stack_top,
                    vector,
                },
            ),
        )
    }
}

impl LocalContext<'_> {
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
    #[path = "../../../../../tests/memory/mmu/aarch64/boot_lower_scope.rs"]
    mod verification;
}

impl crate::memory::mmu::internal::user_buffer::UserBuffer for Domain {}
