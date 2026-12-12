//! Admission of base FP/SIMD and exact SVE and SME save shapes.

use metal::processor::description::aarch64::{
    isa::{Aarch64Extension, Aarch64Isa},
    status::Cpacr,
};

/// Select the actual save shape only when both capability and access agree.
/// Raw descriptions cannot themselves establish the live execution profile.
fn base_simd(isa: Aarch64Isa, access: Cpacr) -> bool {
    floating_simd(isa, access) && access.scalable().bits() == 0 && access.streaming().bits() == 0
}

fn floating_simd(isa: Aarch64Isa, access: Cpacr) -> bool {
    isa.has(Aarch64Extension::Float)
        && isa.has(Aarch64Extension::AdvSimd)
        && isa.has(Aarch64Extension::HalfPrecision) == isa.has(Aarch64Extension::SimdHalfPrecision)
        && access.floating().permits_el1()
}

fn sve_128_allowed(isa: Aarch64Isa, access: Cpacr, pfr1: u64) -> bool {
    floating_simd(isa, access)
        && access.scalable().permits_el1()
        && access.streaming().bits() == 0
        && isa.has(Aarch64Extension::ScalableVector)
        // This profile has no Streaming SVE or ZA relationship.
        && (pfr1 >> 24) & 0xf == 0
}

fn sme_128_allowed(isa: Aarch64Isa, access: Cpacr, pfr1: u64) -> bool {
    floating_simd(isa, access)
        && access.scalable().permits_el1()
        && access.streaming().permits_el1()
        && isa.has(Aarch64Extension::ScalableVector)
        && matches!((pfr1 >> 24) & 0xf, 1 | 2)
}

/// Qualify the ordinary ABI and the native state it can be interrupted in.
/// The caller has checked the actual EL1 context and its ordinary mask.
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub(crate) fn ready() -> bool {
    use crate::processor::execution::El1Execution;
    use metal::processor::execution::arm::Execution;
    let controls = unsafe { El1Execution::profile() };
    let isa = Aarch64Isa::describe(controls.features);
    let access = Cpacr::from_bits(controls.access);
    if base_simd(isa, access) {
        return true;
    }
    let streaming = sme_128_allowed(isa, access, controls.additional);
    if !streaming && !sve_128_allowed(isa, access, controls.additional) {
        return false;
    }
    unsafe { El1Execution::fixed_width(streaming) }
}

#[cfg(test)]
#[path = "../tests/processor/execution_profile.rs"]
mod tests;
