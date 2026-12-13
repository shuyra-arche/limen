//! The linked Image's immutable translation operations.

#[cfg(target_arch = "riscv64")]
use crate::memory::mmu::riscv64::SupervisorOperations;
#[cfg(target_arch = "x86_64")]
use crate::memory::mmu::x86_64::LongModeOperations;

unsafe extern "Rust" {
    #[cfg(target_arch = "riscv64")]
    static LIMEN_RISCV_TRANSLATION: SupervisorOperations;
    #[cfg(target_arch = "x86_64")]
    static LIMEN_X86_TRANSLATION: LongModeOperations;
}

#[cfg(target_arch = "riscv64")]
pub(crate) fn riscv_translation() -> &'static SupervisorOperations {
    unsafe { &LIMEN_RISCV_TRANSLATION }
}

#[cfg(target_arch = "x86_64")]
pub(super) fn x86_translation() -> &'static LongModeOperations {
    unsafe { &LIMEN_X86_TRANSLATION }
}
