//! Use the original admitted counter through Chrono.

mod clock;
pub use clock::{Clock, Deadline, Sample};

pub(in crate::chrono) mod counter;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use counter::BindError;

mod meter;
pub(crate) use meter::{Meter, PreparedMeter};
mod receipt;
pub use receipt::MeterReceipt;
mod timing;

pub use timing::{DurationBounds, LocalTiming, StopBounds, TimingBounds};
