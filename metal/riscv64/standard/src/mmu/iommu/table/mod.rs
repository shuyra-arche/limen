//! Owned Sv39 device pages and their original native directory bindings.
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal::memory::mmu::external::table::Root;

use super::{
    Context, Controller, Error,
    translation::{Access, Roots, Sv39},
};
#[cfg(all(
    all(target_arch = "riscv64", target_os = "none"),
    target_arch = "riscv64"
))]
use metal::memory::access::treaty::register::synchronize_device;
use metal::memory::mmu::{
    external::{
        table::{self, Format, LeafAccess},
        usage::TreeBinding,
    },
    table::{TableError, TableId, TableStore},
    treaty::TableMaterial,
};
use metal::model::PhysicalAddress;

impl From<Access> for LeafAccess {
    fn from(access: Access) -> Self {
        match access {
            Access::Read => Self::Read,
            Access::ReadWrite => Self::ReadWrite,
        }
    }
}

// Sv39's coherent walk uses eager A/D and unprivileged, non-executable data pages.
unsafe impl Format for Sv39 {
    fn levels(self) -> usize {
        3
    }
    fn accepts_iova(self, address: u64) -> bool {
        metal::memory::mmu::sv::is_canonical(address, 39)
    }
    fn table_page(self, address: u64) -> bool {
        self.branch_entry(PhysicalAddress::new(address)).is_ok()
    }
    fn branch_word(self, _level: usize, child: u64) -> Option<u64> {
        self.branch_entry(PhysicalAddress::new(child)).ok()
    }
    fn leaf_word(self, frame: u64, access: LeafAccess) -> Option<u64> {
        let access = match access {
            LeafAccess::Read => Access::Read,
            LeafAccess::ReadWrite => Access::ReadWrite,
            LeafAccess::Write => return None,
        };
        self.leaf_entry(PhysicalAddress::new(frame), access).ok()
    }
    unsafe fn publish(self, _bytes: *const u8, _length: usize) {
        #[cfg(all(
            all(target_arch = "riscv64", target_os = "none"),
            target_arch = "riscv64"
        ))]
        synchronize_device();
    }
}

// The observed profile fixes Sv39. Native binding checks the exact device,
// root and PSCID against the retained directory.
unsafe impl TreeBinding for Controller<'_> {
    type Format = Sv39;
    fn tree_context(
        &self,
        format: Sv39,
        root: u64,
        device: u32,
        pscid: u32,
    ) -> Result<Context<Roots>, Error> {
        if Sv39::from_profile(self.profile())? != format {
            return Err(Error::Mode);
        }
        Ok(Context {
            device,
            pscid,
            root: PhysicalAddress::new(root).into(),
        })
    }
    fn busy() -> Error {
        Error::Busy
    }
    fn stale() -> Error {
        Error::Stale
    }
}

/// Install a private 4 KiB Sv39 leaf in the original table Cell.
///
/// # Safety
/// Keep the frame and its authorization and visibility through native retirement.
pub unsafe fn map_leaf<M: TableMaterial>(
    table: &TableStore<M, Sv39>,
    id: TableId,
    index: usize,
    physical: PhysicalAddress,
    access: Access,
    mode: M::Mode,
) -> Result<(), TableError<M::Error>> {
    unsafe { table::map_leaf(table, id, index, physical, access, mode) }
}
