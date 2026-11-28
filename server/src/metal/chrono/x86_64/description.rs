//! Exact TSC frequency from architectural description facts.

use core::num::NonZeroU64;

/// Interpret CPUID.15H’s crystal and ratio as exact whole Hertz.
pub fn frequency(denominator: u32, numerator: u32, crystal_hertz: u32) -> Option<NonZeroU64> {
    let denominator = NonZeroU64::new(u64::from(denominator))?;
    let scaled = u64::from(numerator) * u64::from(crystal_hertz);
    // The common Clock represents whole Hertz. Reject a fractional result.
    if !scaled.is_multiple_of(denominator.get()) {
        return None;
    }
    NonZeroU64::new(scaled / denominator)
}

#[cfg(test)]
#[path = "../../../../tests/metal/chrono/x86_64.rs"]
mod tests;
