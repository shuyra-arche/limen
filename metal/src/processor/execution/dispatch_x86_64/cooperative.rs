//! Metal admission for the Win64 cooperative continuation.

use super::execution;

// Ordinary compiler-generated code uses the base ABI. AVX is admitted only
// for trusted asynchronous native spans with the complete xstate Frame.
#[cfg(target_feature = "avx")]
compile_error!("cooperative x86_64 requires the base x87/SSE execution profile");

pub(in crate::processor::execution) fn ready() -> bool {
    unsafe { (execution().profile_ready)(false) }
}

use crate::memory::mmu::treaty::Context as NativeContext;

pub(in crate::processor::execution) fn ready_in(context: NativeContext) -> bool {
    context.is_current() && ready()
}

// An ordinary root switch does not qualify asynchronous rooted recovery.
pub(in crate::processor::execution) const ROOTED_STOP: Option<fn(NativeContext) -> bool> = None;
