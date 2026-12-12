//! Metal admission for the Win64 cooperative continuation.

use super::execution;

// Ordinary compiler-generated code uses the base ABI. AVX is admitted only
// for trusted asynchronous native spans with the complete xstate Frame.
#[cfg(target_feature = "avx")]
compile_error!("cooperative x86_64 requires the base x87/SSE execution profile");

pub(in crate::processor::execution) fn ready() -> bool {
    unsafe { (execution().profile_ready)(false) }
}
