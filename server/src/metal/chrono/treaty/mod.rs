//! Use the original admitted counter through Chrono.

mod clock;
pub use clock::{Clock, Deadline, Sample};

#[cfg(any(limen_target, test))]
pub(in crate::metal::chrono) mod counter;

#[cfg(any(test, all(limen_cooperative, target_arch = "riscv64")))]
mod meter;
#[cfg(all(limen_cooperative, target_arch = "riscv64"))]
pub(crate) use meter::{Meter, MeterReceipt, PreparedMeter};
#[cfg(any(limen_target, test))]
mod timing;
#[cfg(all(test, not(limen_target)))]
use timing::{DurationBounds, LocalTiming};
#[cfg(limen_target)]
pub use timing::{DurationBounds, LocalTiming, StopBounds, TimingBounds};
