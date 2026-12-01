//! Owned Sv39 device pages and their original native directory bindings.
#[cfg(limen_cooperative)]
pub use crate::metal::memory::mmu::external::table::{
    DeviceLeaf, FrozenTree, IdleEdit, TreeRetirement, TreeUse, TreeUsePhase,
};

use super::{
    Context, Controller, Error,
    translation::{Access, Roots, Sv39},
};
use crate::metal::{
    memory::mmu::{
        external::table::{self, DeviceAccess, DeviceBinding, DeviceFormat},
        table::{TableError, TableId, TableStore},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{ExternalAddress, PhysicalAddress};

impl From<Access> for DeviceAccess {
    fn from(access: Access) -> Self {
        match access {
            Access::Read => Self::Read,
            Access::ReadWrite => Self::ReadWrite,
        }
    }
}

// Sv39's coherent walk uses eager A/D and unprivileged, non-executable data pages.
unsafe impl DeviceFormat for Sv39 {
    fn levels(self) -> usize {
        3
    }
    fn accepts_iova(self, address: ExternalAddress) -> bool {
        crate::metal::memory::mmu::sv::is_canonical(address.get(), 39)
    }
    fn table_page(self, address: PhysicalAddress) -> bool {
        self.branch_entry(address).is_ok()
    }
    fn branch_word(self, _level: usize, child: PhysicalAddress) -> Option<u64> {
        self.branch_entry(child).ok()
    }
    fn leaf_word(self, frame: PhysicalAddress, access: DeviceAccess) -> Option<u64> {
        let access = match access {
            DeviceAccess::Read => Access::Read,
            DeviceAccess::ReadWrite => Access::ReadWrite,
            DeviceAccess::Write => return None,
        };
        self.leaf_entry(frame, access).ok()
    }
    unsafe fn publish(self, _bytes: *const u8, _length: usize) {
        #[cfg(all(limen_target, target_arch = "riscv64"))]
        unsafe {
            core::arch::asm!("fence iorw, iorw", options(nostack))
        };
    }
}

impl DeviceBinding for Controller<'_> {
    type Format = Sv39;
    fn tree_context(
        &self,
        format: Sv39,
        root: PhysicalAddress,
        device: u32,
        pscid: u32,
    ) -> Result<Context<Roots>, Error> {
        if Sv39::from_profile(self.profile())? != format {
            return Err(Error::Mode);
        }
        Ok(Context {
            device,
            pscid,
            root: root.into(),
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
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    unsafe { table::map_leaf(table, id, index, physical, access, mode) }
}
