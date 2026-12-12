//! Actual x86_64 local translation control observations.
use super::internal::x86_64::{context::Controls as Snapshot, format::Format};
use crate::model::PhysicalAddress;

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
    fn root(controls: Snapshot) -> PhysicalAddress;
    fn with_root(format: Format, controls: Snapshot, root: PhysicalAddress) -> Option<Snapshot>;
    /// Interpret only supported active root profiles.
    fn qualify(controls: Snapshot, features: PhysicalFeatures) -> Option<Format>;
    /// # Safety
    /// The caller is executing on the admitted processor with CR/MSR access.
    unsafe fn controls() -> Controls;

    fn flags() -> usize;
    fn features() -> Option<PhysicalFeatures>;
}

pub struct LongModeOperations {
    pub untagged: fn(Snapshot) -> bool,
    pub root: fn(Snapshot) -> PhysicalAddress,
    pub with_root: fn(Format, Snapshot, PhysicalAddress) -> Option<Snapshot>,
    pub qualify: fn(Snapshot, PhysicalFeatures) -> Option<Format>,
    pub controls: unsafe fn() -> Controls,
    pub flags: fn() -> usize,
    pub features: fn() -> Option<PhysicalFeatures>,
}

impl LongModeOperations {
    pub const fn new<R: LongModeTranslation>() -> Self {
        Self {
            untagged: R::untagged,
            root: R::root,
            with_root: R::with_root,
            qualify: R::qualify,
            controls: R::controls,
            flags: R::flags,
            features: R::features,
        }
    }
}
