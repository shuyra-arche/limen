//! Exact TSC frequency from architectural description facts.

use core::num::NonZeroU64;

#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
use crate::metal::processor::treaty::ProcessorId;
#[cfg(all(limen_target, target_arch = "x86_64"))]
use crate::metal::processor::treaty::try_current_processor;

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

/// Admission failures retain the distinct native facts that could not
/// establish a local invariant TSC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Context,
    Absent,
    VariableRate,
    Frequency,
}

/// Actual CPUID facts from one verified processor, not a synthetic
/// firmware description or a grant to read the time register.
#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TscDescription {
    pub(super) processor: ProcessorId,
    present: bool,
    invariant: bool,
    ratio: Option<[u32; 3]>,
}

#[cfg(all(limen_target, target_arch = "x86_64"))]
impl TscDescription {
    pub fn describe() -> Result<Self, Failure> {
        use core::arch::x86_64::__cpuid;

        let processor = try_current_processor().ok_or(Failure::Context)?;
        let basic = __cpuid(0).eax;
        let extended = __cpuid(0x8000_0000).eax;
        let present = basic >= 1 && __cpuid(1).edx & (1 << 4) != 0;
        let invariant = extended >= 0x8000_0007 && __cpuid(0x8000_0007).edx & (1 << 8) != 0;
        let ratio = (basic >= 0x15).then(|| {
            let rate = __cpuid(0x15);
            [rate.eax, rate.ebx, rate.ecx]
        });
        if try_current_processor() != Some(processor) {
            return Err(Failure::Context);
        }
        Ok(Self {
            processor,
            present,
            invariant,
            ratio,
        })
    }
}

#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
impl TscDescription {
    pub(super) fn frequency(self) -> Result<NonZeroU64, Failure> {
        if !self.present {
            return Err(Failure::Absent);
        }
        if !self.invariant {
            return Err(Failure::VariableRate);
        }
        let [denominator, numerator, crystal] = self.ratio.ok_or(Failure::Frequency)?;
        frequency(denominator, numerator, crystal).ok_or(Failure::Frequency)
    }
}

#[cfg(test)]
#[path = "../../../../tests/metal/chrono/x86_64.rs"]
mod tests;
