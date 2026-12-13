//! Shared CPU translation and I/O binding contracts.
//!
//! Image provider selection belongs to [`super::assembly`]. CPU tree and
//! layout consumers also use [`super::internal`]; that module is not private
//! merely because it names the internal translation domain.

pub use super::external::usage::controller as external;
pub use super::internal::installation::Installation;
mod material;
pub use super::internal::installation::{Context, LocalContext, LocalInstall};
pub use material::{AcquireError, TableMaterial, TableMaterialInfo};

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
