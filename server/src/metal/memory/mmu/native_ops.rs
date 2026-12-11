//! The linked Image's immutable translation operations.

use metal::memory::mmu::native::MaintenanceSet;
#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
use metal::memory::mmu::native::RootOperations;
#[cfg(target_arch = "riscv64")]
use metal::memory::mmu::riscv64::SupervisorOperations;
#[cfg(target_arch = "x86_64")]
use metal::memory::mmu::x86_64::LongModeOperations;

unsafe extern "Rust" {
    static LIMEN_MMU_MAINTENANCE: MaintenanceSet;
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    static LIMEN_MMU_ROOT: RootOperations;
    #[cfg(target_arch = "riscv64")]
    static LIMEN_RISCV_TRANSLATION: SupervisorOperations;
    #[cfg(target_arch = "x86_64")]
    static LIMEN_X86_TRANSLATION: LongModeOperations;
}

pub(super) fn maintenance() -> &'static MaintenanceSet {
    unsafe { &LIMEN_MMU_MAINTENANCE }
}

#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
pub(super) fn root_register() -> &'static RootOperations {
    unsafe { &LIMEN_MMU_ROOT }
}

#[cfg(target_arch = "riscv64")]
pub(in crate::metal) fn riscv_translation() -> &'static SupervisorOperations {
    unsafe { &LIMEN_RISCV_TRANSLATION }
}

#[cfg(target_arch = "x86_64")]
pub(super) fn x86_translation() -> &'static LongModeOperations {
    unsafe { &LIMEN_X86_TRANSLATION }
}
