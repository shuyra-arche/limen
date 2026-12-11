//! Shared CPU translation and I/O binding contracts.

pub(crate) use super::external::usage::controller as external;
pub use super::internal::installation::Installation;
mod material;
pub use super::internal::installation::{Context, LocalContext, LocalInstall};
pub use material::{TableMaterial, TableMaterialInfo};

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::memory::mmu::arm::El1Operations;
#[cfg(limen_target)]
#[doc(hidden)]
pub use metal::memory::mmu::native::{MaintenanceSet, RootOperations};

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

use crate::metal::module::treaty::Contract;

/// Query the active base translation granule using the native integer ABI.
/// The entry takes no arguments and returns the base size in bytes, or zero
/// when the active translation configuration is unsupported.
pub const GEOMETRY: Contract<'static> = Contract::new(b"shuyra,mmu-geometry", 1, 1);
