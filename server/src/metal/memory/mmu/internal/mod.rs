//! CPU address translation, organized by the processor ISA.

pub mod aarch64;
pub mod riscv64;
pub mod x86_64;

use super::descriptor;
#[cfg(limen_cooperative)]
pub(crate) use descriptor::PAGE_BYTES;
pub(super) mod format;
pub use format::InternalFormat;
pub(super) mod installation;
#[cfg(limen_target)]
mod native_installation;
mod table;
pub use table::{OwnedBranch, OwnedTable, map_leaf, read_private};
#[cfg(limen_target)]
mod owned;
#[cfg(limen_target)]
pub use owned::{LocalRoot, LocalTableError, RetainedRoot};
#[cfg(limen_cooperative)]
pub use owned::{LocalTranslation, RootRetirement, TranslationPhase};
#[cfg(all(limen_cooperative, target_arch = "riscv64"))]
pub use owned::{SharedHart, SharedInstallation};

#[cfg(all(limen_target, target_arch = "aarch64"))]
type Native<'scope> = aarch64::installation::NativeRoot;
#[cfg(all(limen_target, target_arch = "riscv64"))]
type Native<'scope> = riscv64::installation::NativeRoot<'scope>;
#[cfg(all(limen_target, target_arch = "x86_64"))]
type Native<'scope> = x86_64::installation::NativeRoot;
