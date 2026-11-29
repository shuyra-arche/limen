//! Architectural capabilities from supplied, individually identified CPUID leaves.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum X86Extension {
    X87,
    Tsc,
    Msr,
    Apic,
    Pat,
    Fxsave,
    Sse,
    Sse2,
    X2Apic,
    TscDeadline,
    Xsave,
    Avx,
}

/// CPUID.01H.ECX/EDX, retained without claiming current register access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct X86Isa {
    ecx: u32,
    edx: u32,
}

impl X86Isa {
    pub const fn from_leaf_one(ecx: u32, edx: u32) -> Self {
        Self { ecx, edx }
    }

    pub const fn leaf_one(self) -> [u32; 2] {
        [self.ecx, self.edx]
    }

    pub const fn has(self, extension: X86Extension) -> bool {
        let (word, bit) = match extension {
            X86Extension::X87 => (self.edx, 0),
            X86Extension::Tsc => (self.edx, 4),
            X86Extension::Msr => (self.edx, 5),
            X86Extension::Apic => (self.edx, 9),
            X86Extension::Pat => (self.edx, 16),
            X86Extension::Fxsave => (self.edx, 24),
            X86Extension::Sse => (self.edx, 25),
            X86Extension::Sse2 => (self.edx, 26),
            X86Extension::X2Apic => (self.ecx, 21),
            X86Extension::TscDeadline => (self.ecx, 24),
            X86Extension::Xsave => (self.ecx, 26),
            X86Extension::Avx => (self.ecx, 28),
        };
        word & (1 << bit) != 0
    }

    /// Execution environment indication, not an instruction extension.
    pub const fn hypervisor(self) -> bool {
        self.ecx & (1 << 31) != 0
    }
}

/// CPUID.80000001H.EDX. A caller first establishes that the leaf exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExtendedFeatures(u32);

impl ExtendedFeatures {
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn gigabyte_pages(self) -> bool {
        self.0 & (1 << 26) != 0
    }
}

/// CPUID.80000007H.EDX. Invariance is not a frequency or a timing bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerFeatures(u32);

impl PowerFeatures {
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn invariant_tsc(self) -> bool {
        self.0 & (1 << 8) != 0
    }
}

/// CPUID.0DH.01H.EAX, independent of the current XCR0 or IA32_XSS state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XsaveFeatures(u32);

impl XsaveFeatures {
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn supervisor_state(self) -> bool {
        self.0 & (1 << 3) != 0
    }
}
