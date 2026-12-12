//! Independent x86 processor status register descriptions.

/// Supplied CS selector. Its low two bits describe privilege, not the
/// validity of the referenced descriptor or an installed execution context.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeSelector(u16);

impl CodeSelector {
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn ring_zero(self) -> bool {
        self.0 & 3 == 0
    }
}

/// Supplied RFLAGS, including the fields used by the return contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Flags(usize);

impl Flags {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn interrupts_masked(self) -> bool {
        self.0 & (1 << 9) == 0
    }

    pub const fn nested_task(self) -> bool {
        self.0 & (1 << 14) != 0
    }

    pub const fn virtual_8086(self) -> bool {
        self.0 & (1 << 17) != 0
    }

    pub const fn trap_enabled(self) -> bool {
        self.0 & (1 << 8) != 0
    }
}

/// Supplied CR0. Its fields do not independently qualify the save shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cr0(usize);

impl Cr0 {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn paging(self) -> bool {
        self.0 & (1 << 31) != 0
    }

    pub const fn emulation(self) -> bool {
        self.0 & (1 << 2) != 0
    }

    pub const fn switched(self) -> bool {
        self.0 & (1 << 3) != 0
    }
}

/// Supplied CR4; OS state controls are distinct from ISA feature presence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cr4(usize);

impl Cr4 {
    pub const fn from_bits(bits: usize) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> usize {
        self.0
    }

    pub const fn os_fxsave(self) -> bool {
        self.0 & (1 << 9) != 0
    }

    pub const fn os_xsave(self) -> bool {
        self.0 & (1 << 18) != 0
    }

    pub const fn cet_enabled(self) -> bool {
        self.0 & (1 << 23) != 0
    }
}

/// OSXSAVE state reported in supplied CPUID.1.ECX, not XSAVE support.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XsaveReport(u32);

impl XsaveReport {
    pub const fn from_ecx(ecx: u32) -> Self {
        Self(ecx)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn enabled(self) -> bool {
        self.0 & (1 << 27) != 0
    }
}
