//! A frozen device translation tree retained across directory and command use.
use super::DeviceFormat;
use crate::metal::memory::mmu::external::iommu::translation::Sv39;
use crate::metal::{
    memory::mmu::{
        table::{Exposure, Node, TableError, TableId, TableStore},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::PhysicalAddress;

/// Dropping this handle leaves the original material retained. A copied root
/// address is never evidence that an IOMMU finished using the tree.
#[must_use]
pub struct FrozenTree<M: TableMaterial, F: DeviceFormat = Sv39> {
    pub(super) table: &'static TableStore<M, F>,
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
            page.material.freeze(held).map_err(TableError::Material)?;
            page.exposure = Exposure::Root(());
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
    ) -> Result<TreeRetirement<M, F>, (Self, TableError<M::Error>)> {
        let result = self.table.with_node(self.id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Root(()) {
                return Err(TableError::State);
            }
            unsafe { page.material.thaw(held) }.map_err(TableError::Material)?;
            page.exposure = Exposure::Retiring(self.id);
            Ok(())
        });
        match result {
            Ok(()) => Ok(TreeRetirement::new(self.table, self.id)),
            Err(e) => Err((self, e)),
        }
    }
}

pub type TreeRetirement<M, F = Sv39> = crate::metal::memory::mmu::table::TreeRetirement<M, F>;
