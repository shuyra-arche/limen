//! Native CPU table descriptors and hardware mutation rules.
use metal::{
    memory::mmu::{
        internal::{
            CpuFormat, DescriptorEncoding, Inheritance, InternalFormat, x86_64::format::Format,
        },
        treaty::{LeafAccess, Memory, Privilege},
    },
    model::PhysicalAddress,
};
/// Exact cache encoding selected by the original PAT. MTRR and alias
/// compatibility for the actual range remain the mapping owner's inputs.
fn pat_index(pat: u64, memory: Memory) -> Option<u64> {
    let encoding = match memory {
        Memory::Normal => 6, // Write-back.
        Memory::Device => 0, // Uncacheable.
    };
    (0u64..8).find(|i| ((pat >> (8 * i)) & 0xff) == encoding)
}

pub trait Descriptors {
    fn branch(self, address: PhysicalAddress, privilege: Privilege) -> Option<u64>;
    fn owned_branch(self, address: PhysicalAddress) -> Option<u64>;
    fn inherited_branch(self, original: u64) -> Option<u64>;
    fn matches_branch(self, address: PhysicalAddress, observed: u64) -> bool;
    fn matches_leaf(self, expected: u64, observed: u64) -> bool;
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
    fn branch(self, address: PhysicalAddress, privilege: Privilege) -> Option<u64> {
        let raw = address.get();
        (raw.is_multiple_of(4096) && raw < (1u64 << self.physical_bits()))
            .then_some(raw | 3 | privilege_bit(privilege))
    }

    fn owned_branch(self, address: PhysicalAddress) -> Option<u64> {
        let privilege = if self.user_branches() {
            Privilege::User
        } else {
            Privilege::Kernel
        };
        self.branch(address, privilege)
    }

    /// Retain a present native root branch, excluding user access at the
    /// new root. The original subtree remains under its actual owner.
    /// This encoding check grants no ownership or mapping authority.
    fn inherited_branch(self, original: u64) -> Option<u64> {
        const PRESENT: u64 = 1;
        const LARGE: u64 = 1 << 7;
        const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
        let address = original & ADDRESS;
        (original & PRESENT != 0
            && original & LARGE == 0
            && address != 0
            && address < 1 << self.physical_bits())
        .then_some(original & !privilege_bit(Privilege::User))
    }

    /// Verify an original owned non-leaf descriptor after actual traversal.
    /// The native Accessed bit is the only admitted hardware mutation.
    fn matches_branch(self, address: PhysicalAddress, observed: u64) -> bool {
        self.owned_branch(address) == Some(observed & !(1 << 5))
    }

    /// Verify the exact installed leaf, allowing native A/D updates only.
    fn matches_leaf(self, expected: u64, observed: u64) -> bool {
        const ACCESSED: u64 = 1 << 5;
        const DIRTY: u64 = 1 << 6;
        const WRITABLE: u64 = 1 << 1;
        let mutable = ACCESSED | if expected & WRITABLE != 0 { DIRTY } else { 0 };
        expected & !mutable == observed & !mutable
    }

    /// An initialized leaf for an offline table using the admitted PAT.
    /// The caller retains the physical memory-type and alias relation.
    fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        if level > 2
            || level == 2 && !self.gigabyte()
            || memory == Memory::Device && access == LeafAccess::ReadExecute
        {
            return None;
        }
        let raw = address.get();
        if !raw.is_multiple_of(1 << (12 + 9 * level)) || raw >= 1u64 << self.physical_bits() {
            return None;
        }
        let index = pat_index(self.pat(), memory)?;
        let cache = ((index & 3) << 3) | ((index >> 2) << if level == 0 { 7 } else { 12 });
        let large = if level == 0 { 0 } else { 1 << 7 };
        let rights = match access {
            LeafAccess::ReadOnly => 1u64 << 63,
            LeafAccess::ReadWrite => (1u64 << 63) | 2,
            LeafAccess::ReadExecute => 0,
        };
        Some(raw | cache | large | privilege_bit(privilege) | rights | 1)
    }
}

const fn privilege_bit(privilege: Privilege) -> u64 {
    match privilege {
        Privilege::Kernel => 0,
        Privilege::User => 1 << 2,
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
        Inheritance::OriginalRoot {
            mutable_bits: 1 << 5,
        }
    }
    fn levels(&self, _: Format) -> usize {
        4
    }
    fn user_branches(&self, p: Format) -> bool {
        p.user_branches()
    }

    fn branch(&self, p: Format, address: PhysicalAddress) -> Option<u64> {
        p.owned_branch(address)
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
    fn matches_leaf(&self, p: Format, expected: u64, observed: u64) -> bool {
        p.matches_leaf(expected, observed)
    }
    fn matches_branch(&self, p: Format, address: PhysicalAddress, observed: u64) -> bool {
        p.matches_branch(address, observed)
    }
    fn inherited(&self, p: Format, root: PhysicalAddress, entry: u64) -> Option<u64> {
        if entry & 0x000f_ffff_ffff_f000 == root.get() {
            return None;
        }
        p.inherited_branch(entry)
    }
}
