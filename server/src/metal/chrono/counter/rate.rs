//! Checked scaling of native counts at the admitted whole-Hertz rate.

use core::{num::NonZeroU64, time::Duration};

const NANOS_PER_SECOND: u128 = 1_000_000_000;

pub(in crate::metal::chrono) enum Rounding {
    Floor,
    Ceil,
}

impl Rounding {
    fn divide(self, numerator: u128, denominator: u128) -> u128 {
        match self {
            Self::Floor => numerator / denominator,
            Self::Ceil => numerator.div_ceil(denominator),
        }
    }
}

pub(in crate::metal::chrono) fn ticks(
    time: Duration,
    frequency: NonZeroU64,
    rounding: Rounding,
) -> Option<u64> {
    let numerator = time.as_nanos().checked_mul(u128::from(frequency.get()))?;
    rounding.divide(numerator, NANOS_PER_SECOND).try_into().ok()
}

pub(in crate::metal::chrono) fn later_count(
    now: u64,
    frequency: NonZeroU64,
    delay: Duration,
) -> Option<u64> {
    let ticks = ticks(delay, frequency, Rounding::Ceil)?;
    now.checked_add(ticks).filter(|count| *count > now)
}

pub(in crate::metal::chrono) fn duration(
    ticks: u64,
    frequency: NonZeroU64,
    rounding: Rounding,
) -> Duration {
    let hz = frequency.get();
    let nanos = rounding.divide(
        u128::from(ticks % hz) * NANOS_PER_SECOND,
        u128::from(hz),
    );
    // A rounded fractional second can carry one second. At u64::MAX
    // seconds, the rate is one Hertz and the fractional part is zero.
    Duration::new(ticks / hz, nanos as u32)
}
