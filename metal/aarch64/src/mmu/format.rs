//! Native CPU table descriptors and hardware mutation rules.
use metal::{
    memory::mmu::{
        internal::{
            CpuFormat, DescriptorEncoding, Inheritance, InternalFormat, aarch64::format::Format,
        },
        treaty::{LeafAccess, Memory, Privilege},
    },
    model::PhysicalAddress,
};

pub trait Descriptors {
    fn branch(self, address: PhysicalAddress) -> Option<u64>;
    fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64>;
}

impl Descriptors for Format {
    fn branch(self, address: PhysicalAddress) -> Option<u64> {
        let raw = address.get();
        (raw.is_multiple_of(4096) && raw < 1 << self.physical_bits()).then_some(raw | 3)
    }

    /// Encode Normal WB or Device-nGnRnE using a matching real MAIR slot.
    /// Page paths and physical aliases must agree on the selected attributes.
    fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        if level > 2 || memory == Memory::Device && access == LeafAccess::ReadExecute {
            return None;
        }
        let raw = address.get();
        if !raw.is_multiple_of(1 << (12 + 9 * level)) || raw >= 1 << self.physical_bits() {
            return None;
        }
        let encoding = match memory {
            Memory::Normal => 0xff,
            Memory::Device => 0x00,
        };
        let attr = (0u64..8).find(|index| (self.mair() >> (8 * index)) & 0xff == encoding)?;
        let mut entry = raw | (attr << 2) | (1 << 10);
        // SH=Inner Shareable for Normal WB; Device is always Outer Shareable.
        if memory == Memory::Normal {
            entry |= 3 << 8;
        } else {
            entry |= 2 << 8;
        }
        entry |= if level == 0 { 3 } else { 1 };
        const UXN: u64 = 1 << 54;
        const PXN: u64 = 1 << 53;
        if privilege == Privilege::User {
            entry |= (1 << 6) | (1 << 11) | PXN;
        } else {
            entry |= UXN;
        }
        if access != LeafAccess::ReadWrite {
            entry |= 1 << 7;
        }
        if access != LeafAccess::ReadExecute {
            entry |= PXN | UXN;
        }
        Some(entry)
    }
}

#[derive(Debug)]
struct Encoding;
pub fn internal(profile: Format) -> InternalFormat {
    InternalFormat::bind::<Encoding, _>(profile)
}
impl CpuFormat<Format> for Encoding {
    const ENCODING: &'static Self = &Encoding;
}
unsafe impl DescriptorEncoding<Format> for Encoding {
    fn index(
        &self,
        p: Format,
        address: metal::model::InternalAddress,
        level: usize,
    ) -> Option<usize> {
        p.index(address, level)
    }
    fn canonical(&self, p: Format, range: metal::model::InternalRange) -> bool {
        p.is_canonical_range(range)
    }
    fn predecessor(&self, _: Format) -> Inheritance {
        Inheritance::PairedRoot
    }
    fn levels(&self, _: Format) -> usize {
        4
    }

    fn branch(&self, p: Format, address: PhysicalAddress) -> Option<u64> {
        p.branch(address)
    }
    fn leaf(
        &self,
        p: Format,
        address: PhysicalAddress,
        level: usize,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        p.leaf(address, level, privilege, access, memory)
    }
    fn inherited(&self, p: Format, root: PhysicalAddress, entry: u64) -> Option<u64> {
        let child = PhysicalAddress::new(entry & 0x0000_ffff_ffff_f000);
        (child.get() != 0 && child != root && p.branch(child) == Some(entry)).then_some(entry)
    }
}
