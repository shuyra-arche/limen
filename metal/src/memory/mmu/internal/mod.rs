//! CPU address translation, organized by the processor ISA.

pub mod aarch64;
pub mod riscv64;
pub mod x86_64;

use super::descriptor;
pub use descriptor::PAGE_BYTES;
mod encoding;
pub(super) mod format;
pub use encoding::{CpuFormat, DescriptorEncoding};
pub use format::InternalFormat;
#[cfg(limen_target)]
mod boot_words;
pub(super) mod installation;
mod native_installation;
mod table;
#[cfg(limen_target)]
pub use boot_words::BootWords;
#[cfg(limen_target)]
mod user_buffer;
pub use table::{OwnedBranch, OwnedTable, map_leaf, map_user_leaf, read_private};
#[cfg(limen_target)]
pub use user_buffer::{copy_view_word, supports_user_buffer, user_buffer_word};
pub mod usage;
pub use usage::{Peer, PeerSlots, SharedInstallation};
pub use usage::{QualifiedRoot, Usage};
pub use usage::{RootRetirement, Translation, TranslationPhase};

#[cfg(all(limen_target, target_arch = "aarch64"))]
type Native<'scope> = aarch64::installation::NativeRoot;
#[cfg(all(limen_target, target_arch = "riscv64"))]
type Native<'scope> = riscv64::installation::NativeRoot<'scope>;
#[cfg(all(limen_target, target_arch = "x86_64"))]
type Native<'scope> = x86_64::installation::NativeRoot;

#[cfg(not(limen_target))]
mod unavailable;
#[cfg(not(limen_target))]
type Native<'scope> = unavailable::Unavailable;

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

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub use usage::LowerSwitch;
