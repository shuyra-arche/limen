//! Memory-management capabilities from the supplied extended CPUID leaves.

use metal::processor::description::x86_64::isa::{Cpuid, X86Extension, X86Isa};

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

use metal::memory::mmu::internal::x86_64::{context::Controls, format::Format};
pub fn four_level_untagged(controls: Controls) -> bool {
    const LA57: usize = 1 << 12;
    const PCIDE: usize = 1 << 17;
    controls.cr4 & (LA57 | PCIDE) == 0
}
pub trait Qualify {
    fn format(self, description: X86Mmu) -> Option<Format>;
}
impl Qualify for Controls {
    /// Test the active non-global, write-protected, NX-enabled profile.
    /// Platform-specific physical address modifiers must already be excluded.
    fn format(self, description: X86Mmu) -> Option<Format> {
        let physical_bits = description.physical_bits();
        const WP_PG: usize = (1 << 16) | (1 << 31);
        const PAE: usize = 1 << 5;
        const PGE: usize = 1 << 7;
        const PKE: usize = 1 << 22;
        const CET: usize = 1 << 23;
        const PKS: usize = 1 << 24;
        const LMA_NXE: u64 = (1 << 10) | (1 << 11);
        if !(four_level_untagged(self)
            && self.cr0 & WP_PG == WP_PG
            && self.efer & LMA_NXE == LMA_NXE
            && self.cr4 & (PAE | PGE | PKE | CET | PKS) == PAE
            && (32..=52).contains(&physical_bits)
            && self.cr3.is_multiple_of(4096)
            && (self.cr3 as u64) < (1u64 << physical_bits))
        {
            return None;
        }
        Some(unsafe { Format::qualified(physical_bits, description.gigabyte_pages(), self.pat?) })
    }
}
