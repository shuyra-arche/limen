//! Standard ASID-zero supervisor address translation.
use super::Translation;
use metal::{
    memory::mmu::{
        internal::riscv64::{context::Satp, format::Format},
        sv::{PAGE_BYTES, PageNumber},
    },
    model::PhysicalAddress,
};

// The standard modes reserve 44 bits for the base page and 16 for ASID.
unsafe impl Satp for Translation {
    fn encode(mode: Format, root: PhysicalAddress) -> Option<u64> {
        let field = match mode {
            Format::Sv39 => 8,
            Format::Sv48 => 9,
            Format::Sv57 => 10,
        };
        Some((field << 60) | PageNumber::new(root, PAGE_BYTES)?.get())
    }

    fn decode(bits: u64) -> Option<(Format, PhysicalAddress)> {
        if bits & (0xffff << 44) != 0 {
            return None;
        }
        let mode = match bits >> 60 {
            8 => Format::Sv39,
            9 => Format::Sv48,
            10 => Format::Sv57,
            _ => return None,
        };
        Some((
            mode,
            PhysicalAddress::new((bits & PageNumber::MASK) * PAGE_BYTES),
        ))
    }
}
