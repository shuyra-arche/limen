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
unsafe extern "Rust" {
    safe static LIMEN_X86_TRANSLATION: crate::memory::mmu::x86_64::LongModeOperations;
}

#[cfg(target_arch = "x86_64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl Controls {
    /// # Safety
    /// Execute with privileged CR and MSR access on the intended processor.
    pub unsafe fn current() -> Self {
        let original = unsafe { (LIMEN_X86_TRANSLATION.controls)() };
        Self {
            cr0: original.cr0,
            cr3: original.cr3,
            cr4: original.cr4,
            efer: original.efer,
            pat: original.pat,
        }
    }

    pub fn four_level_untagged(self) -> bool {
        (LIMEN_X86_TRANSLATION.untagged)(self)
    }
}
