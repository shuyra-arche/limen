//! A retained local observation of a real HPET main counter.

use core::num::NonZeroU64;

const FEMTOSECONDS: u64 = 1_000_000_000_000_000;
const MAXIMUM_PERIOD: u64 = 100_000_000;

/// Decode the nominal whole-Hertz rate reported by the HPET hardware.
/// An unrepresentable fractional rate is not rounded into a trusted clock.
pub fn frequency(period: u32) -> Option<NonZeroU64> {
    let period = u64::from(period);
    if period == 0 || period > MAXIMUM_PERIOD || !FEMTOSECONDS.is_multiple_of(period) {
        return None;
    }
    NonZeroU64::new(FEMTOSECONDS / period)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Scope,
    Capability,
    Busy,
    Unconfirmed,
}

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod counter;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub use counter::{Hpet, Prepared};

#[cfg(test)]
#[path = "../../../tests/chrono/hpet.rs"]
mod tests;
