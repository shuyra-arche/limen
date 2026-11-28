//! Ordinary machine entry checks shared by major and minor CPU startup.

use crate::metal::processor::{
    executor::local::{self, Entry},
    treaty::can_switch,
};
use core::ops::Range;

#[cfg(target_arch = "aarch64")]
use crate::metal::processor::executor::aarch64::entry as native;
#[cfg(target_arch = "riscv64")]
use crate::metal::processor::executor::riscv64::entry as native;
#[cfg(target_arch = "x86_64")]
use crate::metal::processor::executor::x86_64::entry as native;

/// Observe the current CPU while it is using its assigned ordinary stack.
pub(in crate::metal) fn admit(stack: Range<usize>) -> Option<Entry> {
    if !stack.contains(&local::stack_pointer()) {
        return None;
    }
    native::verify()
}

/// Failure to establish an ordinary execution environment.
pub(in crate::metal) enum Failure {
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
pub(in crate::metal) unsafe fn install(
    processor: usize,
    stack: Range<usize>,
    material: &local::Material,
) -> Result<&'static local::Executor, Failure> {
    let entry = admit(stack).ok_or(Failure::Entry)?;
    let local = unsafe { material.bind() };
    unsafe { local.install(processor, entry) };
    if !can_switch() {
        return Err(Failure::Protection);
    }
    Ok(local)
}

/// Confirm the current CPU identity on machines with a native identity register.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub(in crate::metal) fn matches_identity(processor: usize) -> bool {
    processor == native::identity()
}
