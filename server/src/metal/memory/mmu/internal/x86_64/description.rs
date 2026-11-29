//! Memory-management capabilities from the supplied extended CPUID leaves.

use crate::metal::processor::description::x86_64::isa::{Cpuid, X86Extension, X86Isa};

/// Original address-size and extended-feature observations, not active CR3
/// authority. The native consumer establishes availability of both leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct X86Mmu {
    address_sizes: u32,
    extended_features: u32,
    physical_bits: u8,
    gigabyte_pages: bool,
}

impl X86Mmu {
    /// CPUID.80000008H.EAX and CPUID.80000001H.EDX, respectively.
    pub const fn describe(address_sizes: u32, extended_features: u32) -> Self {
        Self {
            address_sizes,
            extended_features,
            physical_bits: address_sizes as u8,
            gigabyte_pages: X86Isa::describe(Cpuid::Extended(extended_features))
                .has(X86Extension::GigabytePages),
        }
    }

    /// Original address-size EAX and extended-feature EDX.
    pub const fn source(self) -> (u32, u32) {
        (self.address_sizes, self.extended_features)
    }

    /// The reported physical width; the actual format checks its own bounds.
    pub const fn physical_bits(self) -> u8 {
        self.physical_bits
    }

    pub const fn gigabyte_pages(self) -> bool {
        self.gigabyte_pages
    }
}
