//! Use the original admitted counter through Chrono.

mod clock;
pub use clock::{Clock, Deadline, Sample};

#[cfg(any(limen_target, test))]
pub(in crate::metal::chrono) mod counter;

#[cfg(any(test, limen_target))]
mod meter;
#[cfg(limen_target)]
pub(crate) use meter::{Meter, MeterReceipt, PreparedMeter};
#[cfg(any(limen_target, test))]
mod timing;
#[cfg(any(limen_target, test))]
pub use timing::{DurationBounds, LocalTiming};
#[cfg(limen_target)]
pub use timing::{StopBounds, TimingBounds};
#[cfg(test)]
pub(crate) use clock::controlled_timing;
