//! Admission of base FP/SIMD and exact SVE and SME save shapes.

use crate::metal::processor::description::aarch64::{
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
    let streaming = sme_128_allowed(isa, access, additional);
    if !streaming && !sve_128_allowed(isa, access, additional) {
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
    bytes == 16 && (!streaming || sme_ready())
}

#[cfg(all(limen_cooperative, target_arch = "aarch64"))]
fn sme_ready() -> bool {
    use core::arch::asm;

    const FA64: u64 = 1 << 63;
    const FA64_ENABLE: u64 = 1 << 31;
    const ZT0_ENABLE: u64 = 1 << 30;
    let (features, controls, state, bytes): (u64, u64, u64, usize);
    unsafe {
        asm!(
            ".arch_extension sme",
            "mrs {}, S3_0_C0_C4_5",
            "mrs {}, S3_0_C1_C2_6",
            "mrs {}, S3_3_C4_C2_2",
            "rdsvl {}, #1",
            out(reg) features, out(reg) controls, out(reg) state, out(reg) bytes,
            options(nomem, nostack, preserves_flags),
        );
    }
    let version = (features >> 56) & 0xf;
    // FA64 permits the complete fixed-width Q and FFR instructions in
    // Streaming mode. SME2 and SME2.1 additionally own ZT0.
    matches!(version, 0..=2)
        && features & FA64 != 0
        && controls & FA64_ENABLE != 0
        && (version == 0 || controls & ZT0_ENABLE != 0)
        && state == 0
        && bytes == 16
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/execution/aarch64.rs"]
mod tests;
