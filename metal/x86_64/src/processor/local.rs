//! Native local register and stack operations for admitted ring-zero entry.

use core::arch::asm;

const GS_BASE: u32 = 0xc000_0101;

pub struct Registers;

// GS_BASE belongs to the admitted ring-zero entry. The legacy initial APIC
// identity is independently corroborated by startup before installation.
unsafe impl metal::processor::local::Registers for Registers {
    unsafe fn address() -> usize {
        unsafe { address() }
    }
    unsafe fn install(address: usize) {
        unsafe { install(address) };
    }
    fn stack_pointer() -> usize {
        stack_pointer()
    }
    unsafe fn firmware_identity() -> Option<usize> {
        Some(initial_apic_id())
    }
}

/// The legacy initial APIC identity, before full-width qualification.
pub fn initial_apic_id() -> usize {
    use metal::processor::entry::x86_64::INITIAL_APIC_SHIFT;

    (core::arch::x86_64::__cpuid(1).ebx >> INITIAL_APIC_SHIFT) as usize
}

/// # Safety
/// The caller is executing an admitted ring-zero entry.
pub unsafe fn address() -> usize {
    let (low, high): (u32, u32);
    unsafe {
        asm!("rdmsr", in("ecx") GS_BASE, out("eax") low, out("edx") high, options(nostack));
    }
    ((high as usize) << 32) | low as usize
}

/// # Safety
/// Only trusted machine entry may change this processor's original GS base.
pub unsafe fn install(address: usize) {
    unsafe {
        asm!("wrmsr", in("ecx") GS_BASE, in("eax") address as u32,
            in("edx") (address >> 32) as u32, options(nostack));
    }
}

pub fn stack_pointer() -> usize {
    let sp: usize;
    unsafe { asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack)) };
    sp
}
