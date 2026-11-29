//! Shared CPU translation and I/O binding contracts.

#[cfg(limen_target)]
pub use super::table::LocalRoot;
#[cfg(limen_cooperative)]
pub use super::table::{LocalTranslation, TableProgress, TranslationPhase};
pub use super::table::{TableBranch, TableError, TableFormat, TableId, TableStore};

pub use super::internal::installation::Installation;
#[cfg(limen_target)]
pub use super::internal::installation::{Context, LocalContext, LocalInstall};

#[cfg(limen_target)]
mod installation;
#[cfg(limen_target)]
pub(in crate::metal::memory::mmu) use installation::NativeInstallation;
pub(super) mod binding;
pub use binding::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingProgress, BindingRejection, BindingSubmission,
};

/// Exact leaf access shared by CPU descriptor encoders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeafAccess {
    ReadOnly,
    ReadWrite,
    ReadExecute,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Privilege {
    Kernel,
    User,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Memory {
    Normal,
    Device,
}

/// A control write can only become uncertain after it was issued.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwitchError {
    Context,
    Scope,
    Current,
    Unconfirmed,
}

use crate::metal::module::treaty::Contract;

/// Query the active base translation granule using the native integer ABI.
/// The entry takes no arguments and returns the base size in bytes, or zero
/// when the active translation configuration is unsupported.
pub const GEOMETRY: Contract<'static> = Contract::new(b"shuyra,mmu-geometry", 1, 1);
