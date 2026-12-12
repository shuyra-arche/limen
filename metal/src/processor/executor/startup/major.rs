//! Major machine entry and its initial stack qualification.

use super::entry;
use core::ops::Range;

#[cfg(limen_handoff = "uefi")]
pub(crate) use super::super::backend::major::major as enter;

/// Qualify the actual major stack before interpreting the firmware inputs.
pub(crate) fn verify(stack: Range<usize>, stack_top: usize) -> bool {
    stack.end == stack_top && entry::admit(stack).is_some()
}
