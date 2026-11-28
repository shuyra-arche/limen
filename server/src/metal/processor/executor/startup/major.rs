//! Major machine entry and its initial stack qualification.

use super::entry;
use core::ops::Range;

#[cfg(all(target_arch = "aarch64", limen_firmware = "uefi"))]
pub(in crate::metal) use crate::metal::processor::executor::aarch64::major::major as enter;
#[cfg(all(target_arch = "x86_64", limen_firmware = "uefi"))]
pub(in crate::metal) use crate::metal::processor::executor::x86_64::major::major as enter;

/// Qualify the actual major stack before interpreting the firmware inputs.
pub(in crate::metal) fn verify(stack: Range<usize>, stack_top: usize) -> bool {
    stack.end == stack_top && entry::admit(stack).is_some()
}
