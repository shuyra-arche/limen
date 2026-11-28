//! Use the original admitted counter through Chrono.

mod clock;
pub use clock::{Clock, Deadline, Sample};

#[cfg(any(limen_target, test))]
pub(in crate::metal::chrono) mod counter;

#[cfg(any(test, limen_cooperative))]
mod meter;
#[cfg(limen_cooperative)]
pub(crate) use meter::{Meter, MeterReceipt, PreparedMeter};
#[cfg(any(limen_target, test))]
mod timing;
#[cfg(all(test, not(limen_target)))]
use timing::{DurationBounds, LocalTiming};
#[cfg(limen_target)]
pub use timing::{DurationBounds, LocalTiming, StopBounds, TimingBounds};
