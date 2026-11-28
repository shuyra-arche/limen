//! Major machine entry and its initial stack qualification.

use super::entry;
use core::ops::Range;

#[cfg(limen_firmware = "uefi")]
pub(in crate::metal) use super::super::backend::major::major as enter;

/// Qualify the actual major stack before interpreting the firmware inputs.
pub(in crate::metal) fn verify(stack: Range<usize>, stack_top: usize) -> bool {
    stack.end == stack_top && entry::admit(stack).is_some()
}
