//! A frozen device translation tree retained across directory and command use.
use super::DeviceFormat;
use crate::metal::{
    memory::mmu::{
        table::{Retirement, Root, TableError, TableId, TableStore},
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};

impl<M: TableMaterial, F: DeviceFormat> Root<M, F> {
    /// Freeze the initialized root. Linked children already retain their
    /// original material and exclude private writers under their parent.
    pub fn prepare(
        table: &'static TableStore<M, F>,
        id: TableId,
        mode: TurnMode,
    ) -> Result<Self, TableError<M::Error>> {
        Root::freeze::<_, TableError<M::Error>>(
            table,
            id,
            table.format.levels(),
            mode,
            |page, held| page.freeze_root(held, ()),
        )
        .map(|(root, ())| root)
    }

    pub fn format(&self) -> F {
        self.table.format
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
        unsafe { self.retire_original((), mode) }
    }
}
