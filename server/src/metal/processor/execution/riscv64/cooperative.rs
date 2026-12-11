//! Server admission for RV64 cooperative continuation transfer.

use crate::metal::{interrupt::riscv64::internal::supervisor, processor::executor::local};

use super::profile;

#[cfg(any(target_feature = "v", target_feature = "zve32x"))]
compile_error!("cooperative RV64 requires ordinary code generation without vector instructions");

/// The native integer-only switch is valid in the verified Bare environment.
pub(in crate::metal::processor::execution) fn ready() -> bool {
    profile::ready()
        // The switch keeps SIE masked. An individually enabled source needs
        // the verified, permanent runtime entry to receive it on either side.
        && (supervisor::all_masked()
            || local::ordinary_local()
                .and_then(|local| local.runtime())
                .is_some_and(|runtime| runtime.covers_enabled()))
}

/// A fixed-local supervisor Unit may switch stacks in its original
/// confirmed working tree. IRQ-driven entry and terminal stack coverage
/// retain their separate admission, so every individual source stays masked.
pub(in crate::metal::processor::execution) fn ready_in(
    context: crate::metal::memory::mmu::treaty::Context,
) -> bool {
    context.is_current()
        && profile::integer(crate::metal::processor::executor::riscv64::entry::status())
        && supervisor::all_masked()
}

/// The caller must separately check the installed timer receiver and its
/// actual comparator coverage. This only admits the exact rooted save
/// shape; it does not relax the all-masked ordinary cooperative gate.
pub(in crate::metal::processor::execution) fn rooted_stop_floor(
    context: crate::metal::memory::mmu::treaty::Context,
) -> bool {
    context.root().is_some()
        && context.is_current()
        && profile::integer(crate::metal::processor::executor::riscv64::entry::status())
}
