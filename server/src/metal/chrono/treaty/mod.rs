//! Use the original admitted counter through Chrono.

mod clock;
pub use clock::{Clock, Deadline, Sample};

#[cfg(any(limen_target, test))]
pub(in crate::metal::chrono) mod counter;
#[cfg(limen_target)]
pub use counter::BindError;

mod meter;
pub(crate) use meter::{Meter, PreparedMeter};
mod receipt;
pub(crate) use receipt::MeterReceipt;
mod timing;
#[cfg(test)]
pub(crate) use clock::controlled_timing;
pub use timing::{DurationBounds, LocalTiming, StopBounds, TimingBounds};
