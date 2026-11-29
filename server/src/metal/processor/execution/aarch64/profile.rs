//! Admission of base FP/SIMD and the exact non-streaming SVE save shape.

use crate::metal::processor::description::aarch64::{
    isa::{Aarch64Extension, Aarch64Isa},
    status::Cpacr,
};

/// Select the actual save shape only when both capability and access agree.
/// Raw descriptions cannot themselves establish the live execution profile.
fn base_simd(isa: Aarch64Isa, access: Cpacr) -> bool {
    floating_simd(isa, access) && access.scalable().bits() == 0
}

fn floating_simd(isa: Aarch64Isa, access: Cpacr) -> bool {
    isa.has(Aarch64Extension::Float)
        && isa.has(Aarch64Extension::AdvSimd)
        && isa.has(Aarch64Extension::HalfPrecision) == isa.has(Aarch64Extension::SimdHalfPrecision)
        && access.floating().permits_el1()
        && access.streaming().bits() == 0
}

fn sve_128_allowed(isa: Aarch64Isa, access: Cpacr, pfr1: u64) -> bool {
    floating_simd(isa, access)
        && access.scalable().permits_el1()
        && isa.has(Aarch64Extension::ScalableVector)
        // This profile has no Streaming SVE or ZA relationship.
        && (pfr1 >> 24) & 0xf == 0
}

/// Observe the same base profile for ordinary and asynchronous execution.
/// The caller has checked the actual EL1 context and its ordinary mask.
#[cfg(all(limen_cooperative, target_arch = "aarch64"))]
pub(in crate::metal::processor::execution) fn ready() -> bool {
    use core::arch::asm;

    let (features, additional, access): (u64, u64, usize);
    unsafe {
        asm!(
            "mrs {}, ID_AA64PFR0_EL1",
            "mrs {}, ID_AA64PFR1_EL1",
            "mrs {}, CPACR_EL1",
            out(reg) features, out(reg) additional, out(reg) access,
            options(nomem, nostack, preserves_flags),
        )
    };
    let isa = Aarch64Isa::describe(features);
    let access = Cpacr::from_bits(access);
    if base_simd(isa, access) {
        return true;
    }
    if !sve_128_allowed(isa, access, additional) {
        return false;
    }
    let bytes: usize;
    unsafe {
        asm!(
            ".arch_extension sve",
            "rdvl {}, #1",
            out(reg) bytes,
            options(nomem, nostack, preserves_flags),
        );
    }
    bytes == 16
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/execution/aarch64.rs"]
mod tests;
