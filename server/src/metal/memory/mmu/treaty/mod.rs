//! Shared CPU translation and I/O binding contracts.

pub(crate) use super::external::usage::controller as external;
pub use super::internal::installation::Installation;
mod material;
pub use super::internal::installation::{Context, LocalContext, LocalInstall};
pub use material::{AcquireError, TableMaterial, TableMaterialInfo};

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::memory::mmu::arm::El1Operations;
#[cfg(limen_target)]
#[doc(hidden)]
pub use metal::memory::mmu::native::{MaintenanceSet, RootOperations};
#[cfg(all(limen_target, target_arch = "riscv64"))]
#[doc(hidden)]
pub use metal::memory::mmu::riscv64::SupervisorOperations;
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal::memory::mmu::x86_64::LongModeOperations;

/// Select original Arm EL1 translation registers and the sealed boot path.
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_arm_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_TRANSLATION: $crate::metal::memory::mmu::treaty::El1Operations =
            $crate::metal::memory::mmu::treaty::El1Operations::new::<$registers>();
    };
}

/// Select native RV64 supervisor access and the original Bare handoff.
#[cfg(all(limen_target, target_arch = "riscv64"))]
#[macro_export]
macro_rules! limen_riscv_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_TRANSLATION: $crate::metal::memory::mmu::treaty::SupervisorOperations =
            $crate::metal::memory::mmu::treaty::SupervisorOperations::new::<$registers>();
    };
}

/// Select native x86_64 local translation observations.
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[macro_export]
macro_rules! limen_x86_translation {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_TRANSLATION: $crate::metal::memory::mmu::treaty::LongModeOperations =
            $crate::metal::memory::mmu::treaty::LongModeOperations::new::<$registers>();
    };
}

/// Select original page-table publication and invalidation for the linked Image.
#[cfg(limen_target)]
#[macro_export]
macro_rules! limen_mmu_maintenance {
    ($operations:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_MMU_MAINTENANCE: $crate::metal::memory::mmu::treaty::MaintenanceSet =
            $crate::metal::memory::mmu::treaty::MaintenanceSet::new::<$operations>();
    };
}

/// Select the native word-sized root register for the linked Image.
#[cfg(limen_target)]
#[macro_export]
macro_rules! limen_mmu_root {
    ($register:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_MMU_ROOT: $crate::metal::memory::mmu::treaty::RootOperations =
            $crate::metal::memory::mmu::treaty::RootOperations::new::<$register>();
    };
}

pub use metal::memory::mmu::binding::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingProgress, BindingRejection, BindingSubmission,
};
pub use metal::memory::mmu::{
    LeafAccess, Memory, Privilege, SwitchError, TableFormat, TableLayout,
};

use metal::module::treaty::Contract;

/// Query the active base translation granule using the native integer ABI.
/// The entry takes no arguments and returns the base size in bytes, or zero
/// when the active translation configuration is unsupported.
pub const GEOMETRY: Contract<'static> = Contract::new(b"shuyra,mmu-geometry", 1, 1);
