//! Copyable local CPU translation controls.

/// Actual EL1 translation registers, also inherited at secondary startup.
/// This snapshot describes controls without granting installation authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    pub mair: u64,
    pub tcr: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub sctlr: u64,
}

#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl Controls {
    /// # Safety
    /// Execute on the intended PE with EL1 translation system register access.
    pub unsafe fn current() -> Self {
        let crate::memory::mmu::arm::El1Controls {
            mair,
            tcr,
            ttbr0,
            ttbr1,
            sctlr,
        } = unsafe { (super::LIMEN_ARM_TRANSLATION.controls)() };
        Self {
            mair,
            tcr,
            ttbr0,
            ttbr1,
            sctlr,
        }
    }
}
