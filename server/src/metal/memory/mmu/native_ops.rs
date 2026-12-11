//! The linked Image's immutable translation operations.

use metal::memory::mmu::native::MaintenanceSet;
#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
use metal::memory::mmu::native::RootOperations;

unsafe extern "Rust" {
    static LIMEN_MMU_MAINTENANCE: MaintenanceSet;
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    static LIMEN_MMU_ROOT: RootOperations;
}

pub(super) fn maintenance() -> &'static MaintenanceSet {
    unsafe { &LIMEN_MMU_MAINTENANCE }
}

#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
pub(super) fn root_register() -> &'static RootOperations {
    unsafe { &LIMEN_MMU_ROOT }
}
