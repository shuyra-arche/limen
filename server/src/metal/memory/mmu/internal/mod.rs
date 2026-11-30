//! CPU address translation, organized by the processor ISA.

pub mod aarch64;
pub mod riscv64;
pub mod x86_64;

pub(super) mod format;
pub(super) mod installation;
#[cfg(limen_target)]
mod owned;
#[cfg(limen_target)]
pub use owned::LocalRoot;
#[cfg(limen_cooperative)]
pub use owned::{LocalTranslation, TranslationPhase};

#[cfg(all(limen_target, target_arch = "aarch64"))]
type Native<'scope> = aarch64::installation::NativeRoot;
#[cfg(all(limen_target, target_arch = "riscv64"))]
type Native<'scope> = riscv64::installation::NativeRoot<'scope>;
#[cfg(all(limen_target, target_arch = "x86_64"))]
type Native<'scope> = x86_64::installation::NativeRoot;
