//! A frozen device translation tree retained across directory and command use.
use super::DeviceFormat;
use crate::metal::memory::mmu::external::iommu::translation::Sv39;
use crate::metal::{
    memory::mmu::{
        table::{TableError, TableId, TableStore},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::PhysicalAddress;

/// Dropping this handle leaves the original material retained. A copied root
/// address is never evidence that an IOMMU finished using the tree.
#[must_use]
pub struct FrozenTree<M: TableMaterial, F: DeviceFormat = Sv39> {
    pub(in crate::metal::memory::mmu::external) table: &'static TableStore<M, F>,
    id: TableId,
    root: PhysicalAddress,
}

impl<M: TableMaterial, F: DeviceFormat> FrozenTree<M, F> {
    /// Freeze the initialized root. Linked children already retain their
    /// original material and exclude private writers under their parent.
    pub fn prepare(
        table: &'static TableStore<M, F>,
        id: TableId,
        mode: TurnMode,
    ) -> Result<Self, TableError<M::Error>> {
        if table.level.checked_add(1) != Some(table.format.levels()) {
            return Err(TableError::Layout);
        }
        let root = table.with_node(id, mode, |node, held| {
            let page = node.private()?;
            page.freeze_root(held, ())?;
            Ok(page.physical().start())
        })?;
        Ok(Self { table, id, root })
    }

    pub fn format(&self) -> F {
        self.table.format
    }

    pub fn id(&self) -> TableId {
        self.id
    }

    pub fn physical(&self) -> PhysicalAddress {
        self.root
    }

    /// # Safety
    /// Exclude future installations of this original root. All directory
    /// entries, cached translations and walks that could still reach its
    /// material must have retired, including every uncertain command. Stop
    /// and settle the original source and interconnect obligations separately.
    pub unsafe fn begin_retirement(
        self,
        mode: TurnMode,
    ) -> Result<Retirement<M, F>, (Self, TableError<M::Error>)> {
        unsafe { self.table.retire_unbound_root(self.id, (), mode) }.map_err(|error| (self, error))
    }
}

pub type Retirement<M, F = Sv39> = crate::metal::memory::mmu::table::Retirement<M, F>;
