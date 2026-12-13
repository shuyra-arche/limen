//! Actual x86_64 local translation control observations.
use super::internal::x86_64::context::Controls as Snapshot;

pub struct Controls {
    pub cr0: usize,
    pub cr3: usize,
    pub cr4: usize,
    pub efer: u64,
    pub pat: Option<u64>,
}

/// The original extended CPUID observations used for paging qualification.
pub struct PhysicalFeatures {
    pub address_size: u32,
    pub extended: u32,
}

/// Physical operations for an admitted long-mode translation.
///
/// # Safety
/// Return the actual local controls and feature leaves. Read PAT only after
/// establishing that the executing processor implements it.
pub unsafe trait LongModeTranslation {
    fn untagged(controls: Snapshot) -> bool;
    /// # Safety
    /// The caller is executing on the admitted processor with CR/MSR access.
    unsafe fn controls() -> Controls;
}

pub struct LongModeOperations {
    pub untagged: fn(Snapshot) -> bool,
    pub controls: unsafe fn() -> Controls,
}

impl LongModeOperations {
    pub const fn new<R: LongModeTranslation>() -> Self {
        Self {
            untagged: R::untagged,
            controls: R::controls,
        }
    }
}
