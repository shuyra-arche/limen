//! Validate the native cooperative entry before ordinary use.

use crate::processor::executor::backend::entry::masked_stack;

pub(in crate::processor::execution) fn ready() -> bool {
    masked_stack() && unsafe { (super::execution().profile_ready)() }
}

use crate::memory::mmu::treaty::Context as NativeContext;

pub(in crate::processor::execution) fn ready_in(context: NativeContext) -> bool {
    context.is_current() && ready()
}

// An ordinary root switch does not qualify asynchronous rooted recovery.
pub(in crate::processor::execution) const ROOTED_STOP: Option<fn(NativeContext) -> bool> = None;
