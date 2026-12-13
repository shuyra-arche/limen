//! Native CPU table descriptors and hardware mutation rules.
use crate::mmu::sv::{ACCESSED, DIRTY, EXECUTE, Pte, READ, USER, WRITE};
use metal::memory::mmu::sv::{PAGE_BYTES, PageNumber};
use metal::{
    memory::mmu::{
        internal::{
            CpuFormat, DescriptorEncoding, Inheritance, InternalFormat, riscv64::format::Format,
        },
        treaty::{LeafAccess, Memory, Privilege},
    },
    model::PhysicalAddress,
};

pub trait Descriptors {
    fn branch(address: PhysicalAddress) -> Option<u64>;
    fn leaf(self, address: PhysicalAddress, level: usize, permission: LeafAccess) -> Option<u64>;
    fn user_page(self, address: PhysicalAddress, access: LeafAccess) -> Option<u64>;
}

impl Descriptors for Format {
    /// Encode a branch using the base supervisor PTE format.
    fn branch(address: PhysicalAddress) -> Option<u64> {
        Some(PageNumber::new(address, PAGE_BYTES)?.branch())
    }

    /// Encode a supervisor-only leaf. Eager A/D bits permit use on Harts
    /// that fault instead of updating them in hardware.
    fn leaf(self, address: PhysicalAddress, level: usize, permission: LeafAccess) -> Option<u64> {
        leaf_with_scope(self, address, level, permission, 0)
    }

    /// Encode one 4 KiB User leaf in the initial Sv39 execution profile.
    /// This provides a descriptor, not a placement or an execution grant.
    fn user_page(self, address: PhysicalAddress, access: LeafAccess) -> Option<u64> {
        if self != Self::Sv39 {
            return None;
        }
        leaf_with_scope(self, address, 0, access, USER)
    }
}
fn leaf_with_scope(
    mode: Format,
    address: PhysicalAddress,
    level: usize,
    permission: LeafAccess,
    scope: u64,
) -> Option<u64> {
    let page = PageNumber::new(address, mode.leaf_size(level)?.get())?;
    let access = match permission {
        LeafAccess::ReadOnly => READ,
        LeafAccess::ReadWrite => READ | WRITE | DIRTY,
        LeafAccess::ReadExecute => READ | EXECUTE,
    };
    Some(page.leaf(ACCESSED | access | scope))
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
        Inheritance::Independent
    }
    fn levels(&self, p: Format) -> usize {
        p.levels()
    }
    fn editable_user(&self, p: Format) -> bool {
        p == Format::Sv39
    }
    fn admits_user_range(&self, p: Format, range: metal::model::InternalRange) -> bool {
        p == Format::Sv39
            && range.start().get() != 0
            && range.end().get() <= 1 << (p.virtual_bits() - 1)
    }

    fn branch(&self, p: Format, address: PhysicalAddress) -> Option<u64> {
        let _ = p;
        Format::branch(address)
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
        match (memory, privilege) {
            (Memory::Normal, Privilege::Kernel) => p.leaf(address, level, access),
            (Memory::Normal, Privilege::User) if level == 0 => p.user_page(address, access),
            _ => None,
        }
    }
    fn user_data(&self, p: Format, value: u64, write: bool) -> Option<PhysicalAddress> {
        const VALID: u64 = 1;
        const PPN: u64 = PageNumber::MASK << 10;
        let required = VALID | READ | USER | ACCESSED | if write { WRITE | DIRTY } else { 0 };
        let permitted = PPN | VALID | READ | WRITE | USER | ACCESSED | DIRTY;
        (p == Format::Sv39 && value & required == required && value & !permitted == 0)
            .then(|| PhysicalAddress::new(((value & PPN) >> 10) * PAGE_BYTES))
    }
}
