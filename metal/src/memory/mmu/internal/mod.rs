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
mod boot_words;
pub(super) mod installation;
pub mod layout;
mod native_installation;
mod table;
pub use boot_words::BootWords;
mod user_buffer;
pub use table::{OwnedBranch, OwnedTable, map_leaf, map_user_leaf, read_private};
pub use user_buffer::{copy_view_word, supports_user_buffer, user_buffer_word};
pub mod usage;
pub use usage::{Peer, PeerSlots, Prefixes, SharedInstallation};
pub use usage::{QualifiedRoot, Usage};
pub use usage::{RootRetirement, Translation, TranslationPhase};

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
type Native<'scope> = aarch64::installation::NativeRoot;
#[cfg(limen_handoff = "sbi")]
type Native<'scope> = riscv64::installation::NativeRoot<'scope>;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
type Native<'scope> = x86_64::installation::NativeRoot;

#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
mod unavailable;
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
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

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub use usage::LowerSwitch;
