//! Native register sources and their admitted rates.

use core::num::NonZeroU64;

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
