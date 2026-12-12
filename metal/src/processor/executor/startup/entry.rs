//! Ordinary machine entry checks shared by major and minor CPU startup.

use crate::processor::{
    execution::terminal::trap as diagnostic,
    executor::local::{self, Entry},
    treaty::{can_switch, entry::EntryControl},
};
use core::ops::Range;

use super::super::backend::entry as native;

/// Observe the current CPU while it is using its assigned ordinary stack.
pub(crate) fn admit(stack: Range<usize>) -> Option<Entry> {
    if !stack.contains(&local::stack_pointer()) {
        return None;
    }
    Entry::admit(native::Native::initial()?, diagnostic::stack_range())
}

/// Failure to establish an ordinary execution environment.
pub(crate) enum Failure {
    Entry,
    Protection,
}

/// Recheck the original entry, bind its fixed local material and install it.
/// A protection failure after installation is terminal, not a retry grant.
///
/// # Safety
/// Only the entering CPU owns the fresh fixed material and its ordinary
/// stack. The entry vectors and their independent terminal stack remain live.
/// No ordinary interrupt or continuation may enter during installation.
pub(crate) unsafe fn install(
    processor: usize,
    stack: Range<usize>,
    material: &local::Material,
) -> Result<&'static local::Executor, Failure> {
    let entry = admit(stack).ok_or(Failure::Entry)?;
    let local = unsafe { material.install(processor, entry) };
    if !can_switch() {
        return Err(Failure::Protection);
    }
    Ok(local)
}

/// Confirm the current CPU identity on machines with a native identity register.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub(crate) fn matches_identity(processor: usize) -> bool {
    native::matches_identity(processor)
}

/// The descriptor was claimed on this hart and the assembly prefix has
/// selected its frozen root before the first Rust instruction.
#[cfg(target_arch = "riscv64")]
pub(super) unsafe fn install_mapped(
    processor: usize,
    stack: Range<usize>,
    material: &local::Material,
    root: usize,
) -> Result<&'static local::Executor, Failure> {
    use crate::memory::mmu::internal::riscv64::context::Context;
    let expected = Context::from_bits(root as u64).ok_or(Failure::Entry)?;
    if expected.root().is_none() || !stack.contains(&local::stack_pointer()) {
        return Err(Failure::Entry);
    }
    let controls = native::initial_in(expected).ok_or(Failure::Entry)?;
    let entry = Entry::admit(controls, diagnostic::stack_range()).ok_or(Failure::Entry)?;
    let local = unsafe { material.install(processor, entry) };
    if !can_switch() {
        return Err(Failure::Protection);
    }
    Ok(local)
}
