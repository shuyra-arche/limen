//! Static CPU translation selection for a final Image.
//!
//! Backend implementations supply the contracts in [`super::native`],
//! `internal::control` and the selected ISA module. These macros bind that
//! provider to the Image; runtime consumers keep using [`super::treaty`]
//! and the retained CPU tree mechanisms in [`super::internal`].

#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use crate::limen_arm_translation;
#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use crate::limen_riscv_translation;
#[cfg(target_arch = "x86_64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use crate::limen_x86_translation;

/// Select original Arm EL1 translation registers and the sealed boot path.
#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_arm_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_LOCAL_TRANSLATION: $crate::memory::mmu::internal::control::InstallationSet =
            $crate::memory::mmu::internal::control::InstallationSet::new::<$registers>();
        #[unsafe(no_mangle)]
        static LIMEN_ARM_TRANSLATION: $crate::memory::mmu::arm::El1Operations =
            $crate::memory::mmu::arm::El1Operations::new::<$registers>();
    };
}

/// Select native RV64 supervisor access and the original Bare handoff.
#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_riscv_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_LOCAL_TRANSLATION: $crate::memory::mmu::internal::control::InstallationSet =
            $crate::memory::mmu::internal::control::InstallationSet::new::<$registers>();
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_TRANSLATION: $crate::memory::mmu::riscv64::SupervisorOperations =
            $crate::memory::mmu::riscv64::SupervisorOperations::new::<$registers>();
    };
}

/// Select native x86_64 local translation observations.
#[cfg(target_arch = "x86_64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_x86_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_LOCAL_TRANSLATION: $crate::memory::mmu::internal::control::InstallationSet =
            $crate::memory::mmu::internal::control::InstallationSet::new::<$registers>();
        #[unsafe(no_mangle)]
        static LIMEN_X86_TRANSLATION: $crate::memory::mmu::x86_64::LongModeOperations =
            $crate::memory::mmu::x86_64::LongModeOperations::new::<$registers>();
    };
}
