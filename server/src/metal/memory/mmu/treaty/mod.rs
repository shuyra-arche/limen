//! Shared CPU translation and I/O binding contracts.

pub(crate) use super::external::usage::controller as external;
pub use super::internal::installation::Installation;
mod format;
mod material;
pub use super::internal::installation::{Context, LocalContext, LocalInstall};
pub use format::{TableFormat, TableLayout};
pub use material::{TableMaterial, TableMaterialInfo};

pub use metal::memory::mmu::binding::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingProgress, BindingRejection, BindingSubmission,
};
pub use metal::memory::mmu::{LeafAccess, Memory, Privilege, SwitchError};

use crate::metal::module::treaty::Contract;

/// Query the active base translation granule using the native integer ABI.
/// The entry takes no arguments and returns the base size in bytes, or zero
/// when the active translation configuration is unsupported.
pub const GEOMETRY: Contract<'static> = Contract::new(b"shuyra,mmu-geometry", 1, 1);
