//! CPU address translation, organized by the processor ISA.

pub mod aarch64;
pub mod riscv64;
pub mod x86_64;

use super::descriptor;
#[cfg(limen_target)]
pub(crate) use descriptor::PAGE_BYTES;
pub(super) mod format;
pub use format::InternalFormat;
pub(super) mod installation;
#[cfg(limen_target)]
mod native_installation;
mod table;
pub use table::{OwnedBranch, OwnedTable, map_leaf, read_private};
#[cfg(limen_target)]
pub mod usage;
#[cfg(limen_target)]
pub use usage::{QualifiedRoot, Usage};
#[cfg(limen_target)]
pub use usage::{Peer, SharedInstallation};
#[cfg(limen_target)]
pub use usage::{RootRetirement, Translation, TranslationPhase};

#[cfg(all(limen_target, target_arch = "aarch64"))]
type Native<'scope> = aarch64::installation::NativeRoot;
#[cfg(all(limen_target, target_arch = "riscv64"))]
type Native<'scope> = riscv64::installation::NativeRoot<'scope>;
#[cfg(all(limen_target, target_arch = "x86_64"))]
type Native<'scope> = x86_64::installation::NativeRoot;

use super::{table::TableError, treaty::SwitchError};

/// Failures from the original local root or its retained table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalTableError<Material> {
    Table(TableError<Material>),
    Switch(SwitchError),
}

impl<Material> From<TableError<Material>> for LocalTableError<Material> {
    fn from(error: TableError<Material>) -> Self {
        Self::Table(error)
    }
}

impl<Material> From<SwitchError> for LocalTableError<Material> {
    fn from(error: SwitchError) -> Self {
        Self::Switch(error)
    }
}
