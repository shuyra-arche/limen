//! Validate the native cooperative entry before ordinary use.

use crate::metal::processor::executor::aarch64::entry::masked_stack;

pub(in crate::metal::processor::execution) fn ready() -> bool {
    masked_stack() && super::profile::ready()
}
