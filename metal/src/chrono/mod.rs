//! Native register sources and their admitted rates.

use core::num::NonZeroU64;

/// The native read for one timebase selected by the image.
///
/// # Safety
/// The read must observe the executing processor's actual counter with this
/// source's required ordering and continuity. It may not substitute a rate,
/// a different processor's counter or an inferred time value.
pub unsafe trait CounterRead {
    /// # Safety
    /// The caller retains the admitted privileged access and time domain.
    unsafe fn read() -> u64;
}

/// A counter whose rate is reported by a native frequency register.
///
/// # Safety
/// The register must report the actual whole-Hertz rate of `CounterRead::read`.
pub unsafe trait CounterFrequency: CounterRead {
    /// # Safety
    /// The caller has admitted access to the original frequency register.
    unsafe fn frequency() -> u64;
}

/// The real read operation and nominal rate of one native register source.
///
/// # Safety
/// The description, rate probe and register must refer to the same actual
/// local timebase. A successful rate probe establishes its exact nonzero
/// whole-Hertz rate. The caller retains the native access and continuity
/// conditions. Reading the register requires no retained source description.
pub unsafe trait Register {
    type Description<'source>;
    type Failure;

    /// # Safety
    /// Verify the original local execution and source access before checking
    /// the rate.
    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure>;

    /// # Safety
    /// Use the same admitted processor, privilege and timebase configuration.
    unsafe fn read() -> u64;
}

mod counter;

pub mod aarch64;
pub mod hpet;
pub mod riscv64;
pub mod treaty;
pub mod x86_64;
