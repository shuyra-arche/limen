//! Admission of the base ABI and exact native asynchronous xstate shapes.

#[cfg(all(limen_cooperative, target_arch = "x86_64"))]
use crate::metal::processor::description::x86_64::status::Flags;
use crate::metal::processor::description::x86_64::{
    isa::{X86Extension, X86Isa},
    status::{Cr0, Cr4, XsaveReport},
};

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

pub(super) const AVX_XCR0: u32 = 0b111;
pub(super) const AVX_XSAVE_BYTES: usize = 832;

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
#[cfg(all(limen_cooperative, target_arch = "x86_64"))]
pub(in crate::metal::processor::execution) struct Observation {
    pub(in crate::metal::processor::execution) flags: Flags,
    control: StateControl,
    maximum_basic_leaf: u32,
    avx: bool,
}

#[cfg(all(limen_cooperative, target_arch = "x86_64"))]
impl Observation {
    pub(in crate::metal::processor::execution) fn read() -> Option<Self> {
        use crate::metal::processor::description::x86_64::isa::Cpuid;
        use core::arch::{asm, x86_64::__cpuid};

        let maximum_basic_leaf = __cpuid(0).eax;
        if maximum_basic_leaf < 1 {
            return None;
        }
        let features = __cpuid(1);
        let (cr0, cr4, flags): (usize, usize, usize);
        unsafe {
            asm!("mov {}, cr0", "mov {}, cr4", "pushfq", "pop {}",
                out(reg) cr0, out(reg) cr4, out(reg) flags);
        }
        let cr0 = Cr0::from_bits(cr0);
        let cr4 = Cr4::from_bits(cr4);
        let flags = Flags::from_bits(flags);
        if !cr0.paging() || !flags.interrupts_masked() {
            return None;
        }
        let isa = X86Isa::describe(Cpuid::LeafOne([features.ecx, features.edx]));
        let control = StateControl::select(isa, cr0, cr4, XsaveReport::from_ecx(features.ecx))?;
        Some(Self {
            flags,
            control,
            maximum_basic_leaf,
            avx: isa.has(X86Extension::Avx),
        })
    }

    /// XGETBV is permitted only after the original controls and ISA agree.
    pub(in crate::metal::processor::execution) fn ready(&self) -> bool {
        use crate::metal::processor::description::x86_64::isa::Cpuid;
        use core::arch::{asm, x86_64::__cpuid_count};

        match self.control {
            StateControl::Legacy => true,
            StateControl::Xcr0 => {
                if self.maximum_basic_leaf < 0x0d {
                    return false;
                }
                let (low, high): (u32, u32);
                unsafe {
                    asm!("xgetbv", in("ecx") 0u32, out("eax") low, out("edx") high,
                        options(nomem, nostack, preserves_flags));
                }
                let bits = u64::from(high) << 32 | u64::from(low);
                if !base_xcr0(bits) {
                    let ymm = __cpuid_count(0x0d, 2);
                    if !avx_xstate(
                        bits,
                        self.avx,
                        __cpuid_count(0x0d, 0).ebx,
                        [ymm.eax, ymm.ebx, ymm.ecx, ymm.edx],
                    ) {
                        return false;
                    }
                }
                let xsave = X86Isa::describe(Cpuid::Xsave(__cpuid_count(0x0d, 1).eax));
                // Both profiles require an empty supervisor set.
                !xsave.has(X86Extension::SupervisorState) || supervisor_state_empty()
            }
        }
    }
}

#[cfg(all(limen_cooperative, target_arch = "x86_64"))]
fn supervisor_state_empty() -> bool {
    const IA32_XSS: u32 = 0xda0;
    let (low, high): (u32, u32);
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") IA32_XSS, out("eax") low, out("edx") high,
            options(nomem, nostack, preserves_flags));
    }
    low == 0 && high == 0
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/execution/x86_64.rs"]
mod tests;
