//! Exposure changes of an original initialized root in its material Turn.
use super::{Exposure, TableError, TableFormat, TableMaterial, TablePage};
#[cfg(limen_cooperative)]
use super::{Node, Retirement, TableId, TableStore, TurnMode};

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
    /// # Safety
    /// The actual usage owner has excluded all hardware walks and edits. Any
    /// borrowed descriptor must be detached under this same material Turn.
    pub(in crate::metal::memory::mmu) unsafe fn thaw_root(
        &mut self,
        held: &mut M::Turn<'_>,
        original: F::RootBorrow,
        next: Exposure<F::RootBorrow>,
    ) -> Result<(), TableError<M::Error>> {
        if self.exposure != Exposure::Root(original) {
            return Err(TableError::State);
        }
        unsafe { self.material.thaw(held) }.map_err(TableError::Material)?;
        self.exposure = next;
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
    ) -> Result<Retirement<M, F>, TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            unsafe { page.thaw_root(held, no_borrow, Exposure::Retiring(id)) }
        })?;
        Ok(Retirement::new(self, id))
    }
}
