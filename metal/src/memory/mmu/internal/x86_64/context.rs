//! Copyable local CPU translation controls.

/// The raw privileged registers inherited by a new logical processor.
/// This snapshot describes controls without granting installation authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    pub cr0: usize,
    pub cr3: usize,
    pub cr4: usize,
    pub efer: u64,
    pub pat: Option<u64>,
}

#[cfg(target_arch = "x86_64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl Controls {
    pub fn four_level_untagged(self) -> bool {
        (crate::memory::mmu::native_ops::x86_translation().untagged)(self)
    }
}
