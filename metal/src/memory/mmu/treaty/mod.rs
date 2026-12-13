//! Shared CPU translation and I/O binding contracts.

pub use super::external::usage::controller as external;
pub use super::internal::installation::Installation;
mod material;
pub use super::internal::installation::{Context, LocalContext, LocalInstall};
pub use material::{AcquireError, TableMaterial, TableMaterialInfo};

#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use crate::memory::mmu::arm::El1Operations;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use crate::memory::mmu::native::{MaintenanceSet, RootOperations};
#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use crate::memory::mmu::riscv64::SupervisorOperations;
#[cfg(target_arch = "x86_64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use crate::memory::mmu::x86_64::LongModeOperations;

/// Select original Arm EL1 translation registers and the sealed boot path.
#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_arm_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_TRANSLATION: $crate::memory::mmu::treaty::El1Operations =
            $crate::memory::mmu::treaty::El1Operations::new::<$registers>();
    };
}

/// Select native RV64 supervisor access and the original Bare handoff.
#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_riscv_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_TRANSLATION: $crate::memory::mmu::treaty::SupervisorOperations =
            $crate::memory::mmu::treaty::SupervisorOperations::new::<$registers>();
    };
}

/// Select native x86_64 local translation observations.
#[cfg(target_arch = "x86_64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_x86_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_TRANSLATION: $crate::memory::mmu::treaty::LongModeOperations =
            $crate::memory::mmu::treaty::LongModeOperations::new::<$registers>();
    };
}

/// Select original page-table publication and invalidation for the linked Image.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_mmu_maintenance {
    ($operations:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_MMU_MAINTENANCE: $crate::memory::mmu::treaty::MaintenanceSet =
            $crate::memory::mmu::treaty::MaintenanceSet::new::<$operations>();
    };
}

/// Select the native word-sized root register for the linked Image.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[macro_export]
macro_rules! limen_mmu_root {
    ($register:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_MMU_ROOT: $crate::memory::mmu::treaty::RootOperations =
            $crate::memory::mmu::treaty::RootOperations::new::<$register>();
    };
}

pub use crate::memory::mmu::binding::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingProgress, BindingRejection, BindingSubmission,
};
pub use crate::memory::mmu::{
    LeafAccess, Memory, Privilege, SwitchError, TableFormat, TableLayout,
};

use crate::module::treaty::Contract;

/// Query the active base translation granule using the native integer ABI.
/// The entry takes no arguments and returns the base size in bytes, or zero
/// when the active translation configuration is unsupported.
pub const GEOMETRY: Contract<'static> = Contract::new(b"shuyra,mmu-geometry", 1, 1);
