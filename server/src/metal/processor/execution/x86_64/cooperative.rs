//! Server admission for the Win64 cooperative continuation.

use super::profile::Observation;

// Ordinary compiler-generated code uses the base ABI. AVX is admitted only
// for trusted asynchronous native spans with the complete xstate Frame.
#[cfg(target_feature = "avx")]
compile_error!("cooperative x86_64 requires the base x87/SSE execution profile");

pub(in crate::metal::processor::execution) fn ready() -> bool {
    Observation::read().is_some_and(|profile| profile.ready())
}
