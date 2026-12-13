//! Admission of the integer-only execution save shape.

use metal::processor::description::riscv64::status::Status;

/// Both live and saved execution require the masked integer save shape.
/// The supplied status does not establish a current or resumable context.
pub(crate) const fn integer(status: Status) -> bool {
    status.masked() && status.extensions_off()
}

#[cfg(test)]
#[path = "../../../tests/processor/execution/profile.rs"]
mod tests;
