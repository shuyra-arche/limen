//! Validate the native cooperative entry before ordinary use.

use crate::processor::executor::aarch64::entry::masked_stack;

pub(in crate::processor::execution) fn ready() -> bool {
    masked_stack() && unsafe { (super::execution().profile_ready)() }
}
