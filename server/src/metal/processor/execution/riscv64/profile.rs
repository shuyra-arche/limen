//! Admission of the integer-only execution save shape.

use crate::metal::processor::description::riscv64::status::Status;

/// Both live and saved execution require the masked integer save shape.
/// The supplied status does not establish a current or resumable context.
pub(in crate::metal::processor::execution) const fn integer(status: Status) -> bool {
    status.masked() && status.extensions_off()
}

/// The cooperative switch additionally requires the current Bare context.
/// Its actual reception coverage is checked by the cooperative consumer.
#[cfg(all(limen_cooperative, target_arch = "riscv64"))]
pub(in crate::metal::processor::execution) fn ready() -> bool {
    use crate::metal::{
        memory::mmu::internal::riscv64::context::Context,
        processor::executor::riscv64::entry::status,
    };

    integer(status()) && Context::current() == Some(Context::BARE)
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/execution/riscv64.rs"]
mod tests;
