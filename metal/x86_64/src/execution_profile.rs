//! Admission of the base ABI and exact native asynchronous xstate shapes.

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
use crate::processor::execution::LongModeExecution;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
use metal::processor::description::x86_64::status::Flags;
use metal::processor::description::x86_64::{
    isa::{X86Extension, X86Isa},
    status::{Cr0, Cr4, XsaveReport},
};
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
use metal::processor::execution::x86_64::Execution;
use metal::processor::execution::x86_64::{AVX_XCR0, AVX_XSAVE_BYTES};

/// Where to check the enabled state components after validating the base controls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StateControl {
    Legacy,
    Xcr0,
}

impl StateControl {
    fn select(isa: X86Isa, cr0: Cr0, cr4: Cr4, report: XsaveReport) -> Option<Self> {
        if !isa.has(X86Extension::X87)
            || !isa.has(X86Extension::Fxsave)
            || !isa.has(X86Extension::Sse)
            || !isa.has(X86Extension::Sse2)
            || cr0.emulation()
            || cr0.switched()
            || !cr4.os_fxsave()
            || cr4.cet_enabled()
        {
            return None;
        }
        match (cr4.os_xsave(), report.enabled()) {
            (false, false) => Some(Self::Legacy),
            (true, true) if isa.has(X86Extension::Xsave) => Some(Self::Xcr0),
            _ => None,
        }
    }
}

const fn base_xcr0(bits: u64) -> bool {
    const X87: u64 = 1;
    const SSE: u64 = 1 << 1;
    bits == (X87 | SSE)
}

fn avx_xstate(bits: u64, avx: bool, bytes: u32, ymm: [u32; 4]) -> bool {
    // Standard-format YMM_Hi128 is XCR0-controlled. Its exact position
    // and size are part of the native Frame, not inferred from AVX alone.
    bits == u64::from(AVX_XCR0)
        && avx
        && bytes == AVX_XSAVE_BYTES as u32
        && ymm[0] == 256
        && ymm[1] == 576
        && ymm[2] & 1 == 0
        && ymm[3] == 0
}

/// One local observation of the common native execution profile.
/// It stays within the immediate masked admission check.
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub(crate) struct Observation {
    pub(crate) flags: Flags,
    control: StateControl,
    maximum_basic_leaf: u32,
    avx: bool,
}

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
impl Observation {
    pub(crate) fn read() -> Option<Self> {
        use metal::processor::description::x86_64::isa::Cpuid;
        let cpuid = LongModeExecution::cpuid;
        let maximum_basic_leaf = cpuid(0, 0)[0];
        if maximum_basic_leaf < 1 {
            return None;
        }
        let [_, _, ecx, edx] = cpuid(1, 0);
        let controls = unsafe { LongModeExecution::controls() };
        let cr0 = Cr0::from_bits(controls.cr0);
        let cr4 = Cr4::from_bits(controls.cr4);
        let flags = Flags::from_bits(controls.flags);
        if !cr0.paging() || !flags.interrupts_masked() {
            return None;
        }
        let isa = X86Isa::describe(Cpuid::LeafOne([ecx, edx]));
        let control = StateControl::select(isa, cr0, cr4, XsaveReport::from_ecx(ecx))?;
        Some(Self {
            flags,
            control,
            maximum_basic_leaf,
            avx: isa.has(X86Extension::Avx),
        })
    }

    /// XGETBV is permitted only after the original controls and ISA agree.
    pub(crate) fn ready(&self) -> bool {
        use metal::processor::description::x86_64::isa::Cpuid;
        match self.control {
            StateControl::Legacy => true,
            StateControl::Xcr0 => {
                if self.maximum_basic_leaf < 0x0d {
                    return false;
                }
                let bits = unsafe { LongModeExecution::xcr0() };
                let cpuid = LongModeExecution::cpuid;
                if !base_xcr0(bits) {
                    if !avx_xstate(bits, self.avx, cpuid(0x0d, 0)[1], cpuid(0x0d, 2)) {
                        return false;
                    }
                }
                let xsave = X86Isa::describe(Cpuid::Xsave(cpuid(0x0d, 1)[0]));
                // Both profiles require an empty supervisor set.
                !xsave.has(X86Extension::SupervisorState)
                    || unsafe { LongModeExecution::xss() == 0 }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/processor/execution_profile.rs"]
mod tests;
