//! Admission of the base FP/SIMD execution save shape.

use crate::metal::processor::description::aarch64::{
    isa::{Aarch64Isa, Floating},
    status::FloatingControl,
};

/// Select the actual save shape only when both capability and access agree.
/// Raw descriptions cannot themselves establish the live execution profile.
fn base_simd(isa: Aarch64Isa, access: FloatingControl) -> bool {
    let floating = isa.floating();
    matches!(floating, Some(Floating::Base | Floating::Half))
        && floating == isa.simd()
        && matches!(access.floating(), 1 | 3)
        && access.scalable() == 0
        && access.streaming() == 0
}

/// Observe the same base profile for ordinary and asynchronous execution.
/// The caller has checked the actual EL1 context and its ordinary mask.
#[cfg(all(limen_cooperative, target_arch = "aarch64"))]
pub(in crate::metal::processor::execution) fn ready() -> bool {
    use core::arch::asm;

    let (features, access): (u64, usize);
    unsafe {
        asm!(
            "mrs {}, ID_AA64PFR0_EL1",
            "mrs {}, CPACR_EL1",
            out(reg) features, out(reg) access,
            options(nomem, nostack, preserves_flags),
        )
    };
    base_simd(
        Aarch64Isa::from_pfr0(features),
        FloatingControl::from_bits(access),
    )
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/execution/aarch64.rs"]
mod tests;
