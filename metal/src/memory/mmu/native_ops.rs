//! The linked Image's immutable translation operations.

use crate::memory::mmu::native::MaintenanceSet;
#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
use crate::memory::mmu::native::RootOperations;
#[cfg(target_arch = "riscv64")]
use crate::memory::mmu::riscv64::SupervisorOperations;
#[cfg(target_arch = "x86_64")]
use crate::memory::mmu::x86_64::LongModeOperations;

// Native control values must fit the selected register ABI. An alias
// alone supplies no root, live scope or installation authority.
#[cfg(target_arch = "riscv64")]
pub(super) type LocalRoot<'scope> = super::internal::riscv64::installation::NativeRoot<'scope>;
#[cfg(target_arch = "aarch64")]
pub(super) type LocalRoot<'scope> = super::internal::aarch64::installation::NativeRoot;
#[cfg(target_arch = "x86_64")]
pub(super) type LocalRoot<'scope> = super::internal::x86_64::installation::NativeRoot;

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
pub(crate) fn riscv_translation() -> &'static SupervisorOperations {
    unsafe { &LIMEN_RISCV_TRANSLATION }
}

#[cfg(target_arch = "x86_64")]
pub(super) fn x86_translation() -> &'static LongModeOperations {
    unsafe { &LIMEN_X86_TRANSLATION }
}
