//! Exposure changes of an original initialized root in its material Turn.
use super::{Exposure, TableError, TableFormat, TableMaterial, TablePage};
#[cfg(limen_cooperative)]
use super::{Node, TableId, TableStore, TreeRetirement, TurnMode};

impl<M: TableMaterial, F: TableFormat> TablePage<M, F> {
    pub(in crate::metal::memory::mmu) fn freeze_root(
        &mut self,
        held: &mut M::Turn<'_>,
        borrow: F::RootBorrow,
    ) -> Result<(), TableError<M::Error>> {
        if !self.initialized || self.exposure != Exposure::Private {
            return Err(TableError::State);
        }
        self.material.freeze(held).map_err(TableError::Material)?;
        self.exposure = Exposure::Root(borrow);
        Ok(())
    }
}

#[cfg(limen_cooperative)]
impl<M: TableMaterial, F: TableFormat> TableStore<M, F> {
    /// # Safety
    /// The caller excludes all native uses, edits and future walks. The
    /// supplied borrow value must denote absence of a retained branch.
    pub(in crate::metal::memory::mmu) unsafe fn retire_unbound_root(
        &'static self,
        id: TableId,
        no_borrow: F::RootBorrow,
        mode: TurnMode,
    ) -> Result<TreeRetirement<M, F>, TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Root(no_borrow) {
                return Err(TableError::State);
            }
            unsafe { page.material.thaw(held) }.map_err(TableError::Material)?;
            page.exposure = Exposure::Retiring(id);
            Ok(())
        })?;
        Ok(TreeRetirement::new(self, id))
    }
}
