//! Native EL1 translation register operations for Arm.
use super::internal::aarch64::{
    context::Controls as Snapshot,
    format::{Format, Root},
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct El1Controls {
    pub mair: u64,
    pub tcr: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub sctlr: u64,
}

#[derive(Clone, Copy)]
pub enum Walk {
    Lower,
    Upper,
}

/// Register transport for one original EL1 translation domain.
///
/// # Safety
/// Observe and install only the executing PE's native stage-one registers.
/// Root replacement must disable the selected walk, invalidate, and restore
/// the requested control value in native order. The relocated Lower sequence
/// must consume the admitted C ABI arguments (TCR, TTBR0, stack, vector).
pub unsafe trait El1Registers {
    /// Interpret only supported active root profiles.
    fn qualify(controls: Snapshot, root: Root, features: u64) -> Option<Format>;
    /// # Safety
    /// The caller has EL1 translation register access on the intended PE.
    unsafe fn controls() -> El1Controls;
    /// # Safety
    /// The current context may read the native MMFR0 feature register.
    unsafe fn features() -> u64;
    /// # Safety
    /// The caller owns this walk, retains both roots, and can continue
    /// through the opposite walk while the selected one is disabled.
    unsafe fn replace(walk: Walk, tcr: u64, root: u64);
    /// Return the relocation-free instruction bytes for Lower replacement
    /// on independently retained Upper code, stack and vector mappings.
    fn boot_lower_code() -> &'static [u8];
}

pub struct El1Operations {
    pub qualify: fn(Snapshot, Root, u64) -> Option<Format>,
    pub controls: unsafe fn() -> El1Controls,
    pub features: unsafe fn() -> u64,
    pub replace: unsafe fn(Walk, u64, u64),
    pub boot_lower_code: fn() -> &'static [u8],
}

impl El1Operations {
    pub const fn new<R: El1Registers>() -> Self {
        Self {
            qualify: R::qualify,
            controls: R::controls,
            features: R::features,
            replace: R::replace,
            boot_lower_code: R::boot_lower_code,
        }
    }
}
