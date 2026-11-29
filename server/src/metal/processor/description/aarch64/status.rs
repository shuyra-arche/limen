//! Actual EL1 stack and exception-mask fields.

pub(in crate::metal) const EL1: usize = 1 << 2;
pub(in crate::metal) const SP_EL1: usize = 1;
pub(in crate::metal::processor) const IRQ_FIQ: usize = 0b0011;
pub(in crate::metal) const ALL_EXCEPTIONS: usize = IRQ_FIQ | 0b1100;
const DAIF_MASK: usize = ALL_EXCEPTIONS << 6;
const IRQ_FIQ_MASK: usize = IRQ_FIQ << 6;

/// Interpret the supplied CurrentEL value, without reading a register.
pub const fn el1(bits: usize) -> bool {
    bits == EL1
}

/// Interpret only the IRQ and FIQ masks of the supplied DAIF value.
pub const fn irq_fiq_masked(mask: usize) -> bool {
    mask & IRQ_FIQ_MASK == IRQ_FIQ_MASK
}

/// Interpret supplied DAIF and SPSel values, not a live entry qualification.
pub const fn masked_stack(mask: usize, select: usize) -> bool {
    mask & DAIF_MASK == DAIF_MASK && select == SP_EL1
}

/// CPACR_EL1 access fields, independently of the implemented ISA features.
#[derive(Clone, Copy)]
pub struct FloatingControl(usize);

impl FloatingControl {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn floating(self) -> usize {
        (self.0 >> 20) & 3
    }

    pub const fn scalable(self) -> usize {
        (self.0 >> 16) & 3
    }

    pub const fn streaming(self) -> usize {
        (self.0 >> 24) & 3
    }
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/description/aarch64/status.rs"]
mod tests;
