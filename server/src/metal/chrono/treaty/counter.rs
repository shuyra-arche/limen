//! The native register source admitted by the original local clock.

use core::num::NonZeroU64;

/// The real read operation and nominal rate of one native register source.
///
/// # Safety
/// The description/probe and register operation must refer to the same
/// actual local timebase. A successful frequency observation must establish
/// its exact nonzero whole-Hertz rate. Once admitted, read must require no
/// borrow of the description or probe; the caller retains all native access,
/// rate and continuity conditions. This does not certify cross-processor
/// synchronization, sampling error or a physical worst-case stop bound.
pub(in crate::metal::chrono) unsafe trait Register {
    type Description<'source>;
    type Failure;

    /// # Safety
    /// The caller verifies the original local execution and source access
    /// prerequisites before observing or checking the rate.
    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure>;

    /// # Safety
    /// The caller is observing the same admitted processor and timebase,
    /// including the required original privilege and configuration.
    unsafe fn read() -> u64;
}

#[cfg(limen_target)]
pub(in crate::metal::chrono) enum BindError<Failure> {
    Context,
    Source(Failure),
}
