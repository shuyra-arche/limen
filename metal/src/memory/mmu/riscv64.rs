//! RV64 privileged access to the original live translation.

use super::internal::riscv64::{
    context::{Context, Satp},
    format::Format,
};
use crate::model::PhysicalAddress;

pub const SUM: usize = 1 << 18;

/// Actual registers at the native Bare handoff point.
pub struct BootControls {
    pub satp: usize,
    pub status: usize,
    pub stack: usize,
    pub vector: usize,
    pub pc: usize,
}

/// Original boot parameters, in the stable entry's a0 through a7 order.
pub struct BootHandoff {
    pub satp: u64,
    pub stack: usize,
    pub vector: usize,
    pub load: usize,
    pub description: usize,
    pub first_word: u64,
    pub arguments: [usize; 2],
    pub entry: usize,
}

/// Machine operations for an admitted RV64 supervisor translation.
///
/// # Safety
/// Use the executing hart's real registers. The word operations open SUM
/// only over the exact aligned load or store and close it before returning.
/// A confirmed boot switch enters the stable image with its original
/// a0-a7 values. Return only when readback proves Bare is still active.
pub unsafe trait SupervisorTranslation: Satp {
    /// # Safety
    /// Execute at the admitted supervisor entry.
    unsafe fn boot_controls() -> BootControls;

    /// # Safety
    /// The original owner retains the admitted mapping and has proved
    /// that this aligned address names its exclusive, accessible RAM.
    /// The hart is masked, with SUM Off.
    unsafe fn read_user_word(address: usize) -> u64;

    /// # Safety
    /// The read requirements apply, and this exact word is writable.
    unsafe fn write_user_word(address: usize, value: u64);

    /// # Safety
    /// The caller owns the masked Bare entry, both roots and the low transfer
    /// code, stack and vector mapping across the switch. The stable code
    /// installs its original stack and vector before making ordinary calls.
    unsafe fn enter(handoff: BootHandoff);
}

pub struct SupervisorOperations {
    pub paged: fn(Format, PhysicalAddress) -> Option<Context>,
    pub from_bits: fn(u64) -> Option<Context>,
    pub decode: fn(u64) -> Option<(Format, PhysicalAddress)>,
    pub boot_controls: unsafe fn() -> BootControls,
    pub read_user_word: unsafe fn(usize) -> u64,
    pub write_user_word: unsafe fn(usize, u64),
    pub enter: unsafe fn(BootHandoff),
}

impl SupervisorOperations {
    pub const fn new<R: SupervisorTranslation>() -> Self {
        Self {
            paged: Context::paged_with::<R>,
            from_bits: Context::from_bits_with::<R>,
            decode: R::decode,
            boot_controls: R::boot_controls,
            read_user_word: R::read_user_word,
            write_user_word: R::write_user_word,
            enter: R::enter,
        }
    }
}
