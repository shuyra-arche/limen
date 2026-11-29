//! Independent AArch64 processor status register descriptions.

pub(in crate::metal) const EL1: usize = 1 << 2;
pub(in crate::metal) const SP_EL1: usize = 1;
pub(in crate::metal::processor) const IRQ_FIQ: usize = 0b0011;
pub(in crate::metal) const ALL_EXCEPTIONS: usize = IRQ_FIQ | 0b1100;
const DAIF_MASK: usize = ALL_EXCEPTIONS << 6;
const IRQ_FIQ_MASK: usize = IRQ_FIQ << 6;

/// Supplied CurrentEL, not a live entry qualification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CurrentEl(usize);

impl CurrentEl {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn el1(self) -> bool {
        self.0 == EL1
    }
}

/// Supplied DAIF; the two mask checks are independent of stack selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Daif(usize);

impl Daif {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn irq_fiq_masked(self) -> bool {
        self.0 & IRQ_FIQ_MASK == IRQ_FIQ_MASK
    }

    pub const fn all_masked(self) -> bool {
        self.0 & DAIF_MASK == DAIF_MASK
    }
}

/// Supplied SPSel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StackSelect(usize);

impl StackSelect {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn uses_sp_el1(self) -> bool {
        self.0 == SP_EL1
    }
}

/// Supplied SPSR_EL1 describes the saved mode, not the current exception level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavedStatus(usize);

impl SavedStatus {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn el1h(self) -> bool {
        self.0 & 0b1_1111 == 0b0101
    }
}

/// One two-bit CPACR_EL1 access field. The original encoding is preserved:
/// equivalent trapping behavior does not make two encodings identical.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access(usize);

impl Access {
    const fn from_bits(bits: usize) -> Self {
        Self(bits & 3)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn permits_el1(self) -> bool {
        matches!(self.0, 1 | 3)
    }
}

/// Supplied CPACR_EL1 access controls, independently of ISA capabilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cpacr(usize);

impl Cpacr {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn floating(self) -> Access {
        Access::from_bits(self.0 >> 20)
    }

    pub const fn scalable(self) -> Access {
        Access::from_bits(self.0 >> 16)
    }

    pub const fn streaming(self) -> Access {
        Access::from_bits(self.0 >> 24)
    }
}

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/description/aarch64/status.rs"]
mod tests;
