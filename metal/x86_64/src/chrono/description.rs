//! Nominal TSC frequency from architectural or qualified KVM description facts.

use core::num::NonZeroU64;

#[cfg(any(test, target_arch = "x86_64"))]
use metal::processor::treaty::ProcessorId;
#[cfg(target_arch = "x86_64")]
use metal::processor::treaty::try_current_processor;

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

// KVM's explicitly advertised timing leaf has kHz units. A different
// hypervisor's maximum leaf does not grant this protocol.
#[cfg(any(test, target_arch = "x86_64"))]
fn kvm_timing_leaf(hypervisor: bool, maximum: u32, signature: [u32; 3]) -> bool {
    hypervisor
        && maximum >= 0x4000_0010
        && maximum < 0x4000_0100
        && signature
            == [
                u32::from_le_bytes(*b"KVMK"),
                u32::from_le_bytes(*b"VMKV"),
                u32::from_le_bytes(*b"M\0\0\0"),
            ]
}

#[cfg(any(test, target_arch = "x86_64"))]
fn kvm_frequency([tsc_khz, _, reserved_ecx, reserved_edx]: [u32; 4]) -> Option<NonZeroU64> {
    if reserved_ecx != 0 || reserved_edx != 0 {
        return None;
    }
    NonZeroU64::new(u64::from(tsc_khz) * 1000)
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
#[cfg(any(test, target_arch = "x86_64"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TscDescription {
    pub(super) processor: ProcessorId,
    present: bool,
    invariant: bool,
    ratio: Option<[u32; 3]>,
    kvm_timing: Option<[u32; 4]>,
}

#[cfg(target_arch = "x86_64")]
impl TscDescription {
    pub fn describe() -> Result<Self, Failure> {
        let processor = try_current_processor().ok_or(Failure::Context)?;
        let facts = Self::read_on(processor);
        if try_current_processor() != Some(processor) {
            return Err(Failure::Context);
        }
        Ok(facts)
    }

    // The caller verifies the processor around this entire CPUID sequence.
    pub(super) fn read_on(processor: ProcessorId) -> Self {
        use core::arch::x86_64::__cpuid;
        use metal::processor::description::x86_64::isa::{Cpuid, X86Extension, X86Isa};

        let basic = __cpuid(0).eax;
        let extended = __cpuid(0x8000_0000).eax;
        let features = (basic >= 1).then(|| {
            let leaf = __cpuid(1);
            X86Isa::describe(Cpuid::LeafOne([leaf.ecx, leaf.edx]))
        });
        let present = features.is_some_and(|isa| isa.has(X86Extension::Tsc));
        let invariant = extended >= 0x8000_0007
            && X86Isa::describe(Cpuid::Power(__cpuid(0x8000_0007).edx))
                .has(X86Extension::InvariantTsc);
        let ratio = (basic >= 0x15).then(|| {
            let rate = __cpuid(0x15);
            [rate.eax, rate.ebx, rate.ecx]
        });
        let kvm_timing = if features.is_some_and(|isa| isa.hypervisor() == Some(true)) {
            let signature = __cpuid(0x4000_0000);
            if kvm_timing_leaf(
                true,
                signature.eax,
                [signature.ebx, signature.ecx, signature.edx],
            ) {
                let rate = __cpuid(0x4000_0010);
                Some([rate.eax, rate.ebx, rate.ecx, rate.edx])
            } else {
                None
            }
        } else {
            None
        };
        Self {
            processor,
            present,
            invariant,
            ratio,
            kvm_timing,
        }
    }
}

#[cfg(any(test, target_arch = "x86_64"))]
impl TscDescription {
    pub(super) fn frequency(self) -> Result<NonZeroU64, Failure> {
        if !self.present {
            return Err(Failure::Absent);
        }
        if !self.invariant {
            return Err(Failure::VariableRate);
        }
        let architectural = match self.ratio {
            // A zero component means the complete architectural rate is
            // not reported. A complete but unrepresentable ratio is an error.
            Some([denominator, numerator, crystal])
                if denominator != 0 && numerator != 0 && crystal != 0 =>
            {
                Some(frequency(denominator, numerator, crystal).ok_or(Failure::Frequency)?)
            }
            _ => None,
        };
        let virtual_rate = match self.kvm_timing {
            None | Some([0, 0, 0, 0]) => None,
            Some(timing) => Some(kvm_frequency(timing).ok_or(Failure::Frequency)?),
        };
        match (architectural, virtual_rate) {
            // Do not silently select between contradictory descriptions.
            // The virtual leaf represents nominal whole kHz, not a bound.
            (Some(exact), Some(reported)) if exact.get().abs_diff(reported.get()) < 1000 => {
                Ok(exact)
            }
            (Some(_), Some(_)) | (None, None) => Err(Failure::Frequency),
            (Some(rate), None) | (None, Some(rate)) => Ok(rate),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/chrono/x86_64.rs"]
mod tests;
