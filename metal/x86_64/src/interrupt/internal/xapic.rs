//! Native qualifiers for the original local xAPIC.

use crate::interrupt::apic::operations::Registers;
use core::arch::{asm, x86_64::__cpuid};

const APIC_BASE: u32 = 0x1b;
const TSC_DEADLINE: u32 = 0x6e0;

pub struct LocalRegisters;

unsafe impl Registers for LocalRegisters {
    fn matches_madt(processor: usize, madt: metal::description::acpi::Madt<'_>) -> bool {
        super::apic::native::matches_madt(processor, madt)
    }
    fn code_selector() -> u16 {
        let code: u16;
        unsafe { asm!("mov {:x}, cs", out(reg) code, options(nomem, nostack, preserves_flags)) };
        code
    }

    fn leaf_one() -> Option<[u32; 2]> {
        if __cpuid(0).eax < 1 {
            return None;
        }
        let leaf = __cpuid(1);
        Some([leaf.ecx, leaf.edx])
    }

    fn flags() -> usize {
        let flags;
        unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
        flags
    }

    unsafe fn base() -> u64 {
        let (low, high): (u32, u32);
        unsafe {
            asm!("rdmsr", in("ecx") APIC_BASE, out("eax") low, out("edx") high,
                options(nomem, nostack, preserves_flags));
        }
        (u64::from(high) << 32) | u64::from(low)
    }

    unsafe fn deadline() -> u64 {
        let (low, high): (u32, u32);
        unsafe {
            asm!(
                "rdmsr",
                in("ecx") TSC_DEADLINE,
                out("eax") low,
                out("edx") high,
                options(nostack, preserves_flags),
            );
        }
        (u64::from(high) << 32) | u64::from(low)
    }

    unsafe fn set_deadline(count: u64) {
        unsafe {
            asm!(
                "mfence",
                "wrmsr",
                in("ecx") TSC_DEADLINE,
                in("eax") count as u32,
                in("edx") (count >> 32) as u32,
                options(nostack, preserves_flags),
            );
        }
    }
}
