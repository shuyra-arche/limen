//! Actual native x86 local-control observation, without MMIO ownership.

use core::arch::{asm, x86_64::__cpuid};

use crate::metal::{
    platform::description::acpi::Madt,
    processor::{
        description::x86_64::{
            isa::{Cpuid, X86Extension, X86Isa},
            status,
        },
        executor::x86_64::entry::initial_identity,
        treaty::{Interrupt, try_current_processor},
    },
};

use super::{Base, Failure, LocalApic, Observation, Probe};

const APIC_BASE: u32 = 0x1b;

fn base_bits() -> Option<u64> {
    let cs: u16;
    unsafe { asm!("mov {:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags)) };
    if !status::CodeSelector::from_bits(cs).ring_zero() {
        return None;
    }
    if __cpuid(0).eax < 1 {
        return None;
    }
    let features = __cpuid(1);
    let isa = X86Isa::describe(Cpuid::LeafOne([features.ecx, features.edx]));
    if !isa.has(X86Extension::Msr) || !isa.has(X86Extension::Apic) {
        return None;
    }
    let (low, high): (u32, u32);
    unsafe {
        asm!("rdmsr", in("ecx") APIC_BASE, out("eax") low, out("edx") high,
            options(nomem, nostack, preserves_flags));
    }
    Some((u64::from(high) << 32) | u64::from(low))
}

fn masked() -> bool {
    let flags: usize;
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    status::Flags::from_bits(flags).interrupts_masked()
}

/// Early discovery precedes installation of the ordinary processor-local record.
pub(crate) fn matches_madt(processor: usize, madt: Madt<'_>) -> bool {
    base_bits().and_then(Base::decode).is_some_and(|base| {
        base.major && initial_identity() == processor && base.matches(processor, madt)
    })
}

fn observe() -> Option<Observation> {
    let bits = base_bits()?;
    let processor = initial_identity();
    if !masked() || try_current_processor().is_none_or(|current| current.get() != processor) {
        return None;
    }
    Some(Observation { bits, processor })
}

impl Probe {
    /// Bind the actual native observation source. No hardware capability is
    /// asserted until the source is read in the current ordinary environment.
    pub const fn native() -> Self {
        Self { read: observe }
    }
}

impl LocalApic<'_> {
    /// The actual captured interrupt grants the local protected borrow. The
    /// ordinary Probe stays unavailable while the Trap frame is authoritative.
    pub(super) fn interrupt_context(&self, irq: &Interrupt<'_>) -> Result<(), Failure> {
        if !irq.is_current()
            || irq.processor().get() != self.processor
            || base_bits().and_then(Base::decode) != Some(self.base)
        {
            return Err(Failure::Scope);
        }
        Ok(())
    }
}
