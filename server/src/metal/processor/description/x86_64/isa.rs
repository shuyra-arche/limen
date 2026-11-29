//! Architectural capabilities from supplied, individually identified CPUID leaves.

use super::super::isa::Extensions;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum X86Extension {
    X87 = 1 << 0,
    Tsc = 1 << 1,
    Msr = 1 << 2,
    Apic = 1 << 3,
    Pat = 1 << 4,
    Fxsave = 1 << 5,
    Sse = 1 << 6,
    Sse2 = 1 << 7,
    X2Apic = 1 << 8,
    TscDeadline = 1 << 9,
    Xsave = 1 << 10,
    Avx = 1 << 11,
    GigabytePages = 1 << 12,
    InvariantTsc = 1 << 13,
    SupervisorState = 1 << 14,
}

/// The exact CPUID fields supplied by the caller. An absent observation
/// is not a zero value. Native consumers establish leaf availability first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cpuid {
    /// CPUID.01H.ECX and EDX.
    LeafOne([u32; 2]),
    /// CPUID.80000001H.EDX.
    Extended(u32),
    /// CPUID.80000007H.EDX.
    Power(u32),
    /// CPUID.0DH.01H.EAX.
    Xsave(u32),
}

/// One supplied CPUID observation and its interpreted capability facts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct X86Isa {
    source: Cpuid,
    extensions: Extensions,
    hypervisor: Option<bool>,
}

impl X86Isa {
    pub const fn describe(source: Cpuid) -> Self {
        let mut extensions = Extensions::new(0, 0);
        let hypervisor = match source {
            Cpuid::LeafOne([ecx, edx]) => {
                let fields = [
                    (X86Extension::X87, edx, 0),
                    (X86Extension::Tsc, edx, 4),
                    (X86Extension::Msr, edx, 5),
                    (X86Extension::Apic, edx, 9),
                    (X86Extension::Pat, edx, 16),
                    (X86Extension::Fxsave, edx, 24),
                    (X86Extension::Sse, edx, 25),
                    (X86Extension::Sse2, edx, 26),
                    (X86Extension::X2Apic, ecx, 21),
                    (X86Extension::TscDeadline, ecx, 24),
                    (X86Extension::Xsave, ecx, 26),
                    (X86Extension::Avx, ecx, 28),
                ];
                let mut index = 0;
                while index < fields.len() {
                    let (extension, word, bit) = fields[index];
                    extensions.record(extension as u16, Some(word & (1 << bit) != 0));
                    index += 1;
                }
                Some(ecx & (1 << 31) != 0)
            }
            Cpuid::Extended(edx) => {
                extensions.record(
                    X86Extension::GigabytePages as u16,
                    Some(edx & (1 << 26) != 0),
                );
                None
            }
            Cpuid::Power(edx) => {
                extensions.record(X86Extension::InvariantTsc as u16, Some(edx & (1 << 8) != 0));
                None
            }
            Cpuid::Xsave(eax) => {
                extensions.record(
                    X86Extension::SupervisorState as u16,
                    Some(eax & (1 << 3) != 0),
                );
                None
            }
        };
        Self {
            source,
            extensions,
            hypervisor,
        }
    }

    pub const fn source(self) -> Cpuid {
        self.source
    }

    pub const fn supports(self, extension: X86Extension) -> Option<bool> {
        self.extensions.supports(extension as u16)
    }

    pub const fn has(self, extension: X86Extension) -> bool {
        matches!(self.supports(extension), Some(true))
    }

    /// Execution environment indication, not an instruction extension.
    pub const fn hypervisor(self) -> Option<bool> {
        self.hypervisor
    }
}
