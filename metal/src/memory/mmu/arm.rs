//! Native EL1 translation register operations for Arm.
use super::internal::aarch64::{
    context::Controls as Snapshot,
    format::{Format, Root},
};
use crate::model::PhysicalAddress;

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct El1Controls {
    pub mair: u64,
    pub tcr: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub sctlr: u64,
}

/// Original upper-half transfer code, independent stack and vectors.
#[derive(Clone, Copy)]
pub struct LowerPath {
    pub entry: usize,
    pub stack_top: usize,
    pub vector: usize,
}

/// Register transport for one original EL1 translation domain.
///
/// # Safety
/// Observe and install only the executing PE's native stage-one registers.
/// Root replacement must disable the selected walk, invalidate, and restore
/// the requested control value in native order. The relocated Lower sequence
/// must consume the admitted C ABI arguments (TCR, TTBR0, stack, vector).
pub unsafe trait El1Registers {
    fn untagged(controls: Snapshot) -> bool;
    fn root(selected: Root, controls: Snapshot) -> PhysicalAddress;
    fn with_root(
        format: Format,
        controls: Snapshot,
        root: PhysicalAddress,
        enabled: Option<u64>,
    ) -> Option<Snapshot>;
    /// # Safety
    /// Preserve the admitted opposite walk and keep the selected translation,
    /// code and stack live throughout replacement and readback.
    unsafe fn install(selected: Root, next: Snapshot, path: Option<LowerPath>);
    /// Select a 48-bit upper walk without disturbing the retained lower walk.
    fn inactive_upper(original: Snapshot) -> Option<u64>;
    fn active_upper(original: Snapshot) -> bool;
    /// Verify the independent transfer path and return its exact lower TCR.
    fn boot_lower(original: Snapshot, upper: Format, path: LowerPath) -> Option<u64>;

    /// Interpret only supported active root profiles.
    fn qualify(controls: Snapshot, root: Root, features: u64) -> Option<Format>;
    /// # Safety
    /// The caller has EL1 translation register access on the intended PE.
    unsafe fn controls() -> El1Controls;
    /// # Safety
    /// The current context may read the native MMFR0 feature register.
    unsafe fn features() -> u64;
    /// Return the relocation-free instruction bytes for Lower replacement
    /// on independently retained Upper code, stack and vector mappings.
    fn boot_lower_code() -> &'static [u8];
}

pub struct El1Operations {
    pub inactive_upper: fn(Snapshot) -> Option<u64>,
    pub active_upper: fn(Snapshot) -> bool,
    pub boot_lower: fn(Snapshot, Format, LowerPath) -> Option<u64>,

    pub untagged: fn(Snapshot) -> bool,
    pub root: fn(Root, Snapshot) -> PhysicalAddress,
    pub with_root: fn(Format, Snapshot, PhysicalAddress, Option<u64>) -> Option<Snapshot>,
    pub install: unsafe fn(Root, Snapshot, Option<LowerPath>),
    pub qualify: fn(Snapshot, Root, u64) -> Option<Format>,
    pub controls: unsafe fn() -> El1Controls,
    pub features: unsafe fn() -> u64,
    pub boot_lower_code: fn() -> &'static [u8],
}

impl El1Operations {
    pub const fn new<R: El1Registers>() -> Self {
        Self {
            inactive_upper: R::inactive_upper,
            active_upper: R::active_upper,
            boot_lower: R::boot_lower,
            untagged: R::untagged,
            root: R::root,
            with_root: R::with_root,
            install: R::install,
            qualify: R::qualify,
            controls: R::controls,
            features: R::features,
            boot_lower_code: R::boot_lower_code,
        }
    }
}
