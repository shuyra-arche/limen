//! Actual native x86 local-control observation, without MMIO ownership.

use crate::interrupt::apic::operations::RegisterOperations;

use metal::{
    description::acpi::Madt,
    processor::{
        description::x86_64::{
            isa::{Cpuid, X86Extension, X86Isa},
            status,
        },
        treaty::{Interrupt, try_current_processor},
    },
};

use super::{Base, Failure, LocalApic, Observation, Probe};

unsafe extern "Rust" {
    pub(super) safe static LIMEN_XAPIC_REGISTERS: RegisterOperations;
}

fn base_bits() -> Option<u64> {
    let cs = (LIMEN_XAPIC_REGISTERS.code_selector)();
    if !status::CodeSelector::from_bits(cs).ring_zero() {
        return None;
    }
    let features = (LIMEN_XAPIC_REGISTERS.leaf_one)()?;
    let isa = X86Isa::describe(Cpuid::LeafOne(features));
    if !isa.has(X86Extension::Msr) || !isa.has(X86Extension::Apic) {
        return None;
    }
    Some(unsafe { (LIMEN_XAPIC_REGISTERS.base)() })
}

fn masked() -> bool {
    let flags = (LIMEN_XAPIC_REGISTERS.flags)();
    status::Flags::from_bits(flags).interrupts_masked()
}

/// Early discovery precedes installation of the ordinary processor-local record.
pub(crate) fn matches_madt(processor: usize, madt: Madt<'_>) -> bool {
    base_bits().and_then(Base::decode).is_some_and(|base| {
        base.major
            && crate::processor::local::initial_apic_id() == processor
            && base.matches(processor, madt)
    })
}

fn observe() -> Option<Observation> {
    let bits = base_bits()?;
    let processor = crate::processor::local::initial_apic_id();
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
