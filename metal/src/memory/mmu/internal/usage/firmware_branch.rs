//! An x86 CPU borrows its own preceding firmware branch for one local use.
use super::{
    BorrowedBranch, Exposure, LocalTableError, Node, Phase, SwitchError, TableError, TableMaterial,
    Usage,
};
use crate::memory::mmu::internal::table::live_entry;
impl<M: TableMaterial> Usage<'_, '_, M> {
    /// The ready tree is still offline and was bound on this processor.
    pub(super) unsafe fn borrow_predecessor(
        &mut self,
        original: core::ptr::NonNull<u64>,
        index: usize,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        let local = self.scope.local_mut()?;
        if local.phase != Phase::BorrowingPredecessor || !local.previous.is_current() {
            return Err(SwitchError::Current.into());
        }
        let branch = BorrowedBranch {
            descriptor: unsafe {
                local
                    .control
                    .original_branch(self.tree.root.table.format, original, index)
            }?,
            original: local.previous.root().ok_or(SwitchError::Scope)?,
            index,
        };
        self.tree
            .root
            .table
            .with_node(self.tree.root.id(), mode, |node, held| {
                let Node::Admitted(page) = node else {
                    return Err(TableError::State);
                };
                if page.exposure != Exposure::Root(None) {
                    return Err(TableError::State);
                }
                let entry = live_entry(page, held, index)?;
                let bit = 1 << (index % 64);
                if self.tree.layout.available[index / 64] & bit == 0 || unsafe { entry.read() } != 0
                {
                    return Err(TableError::Occupied);
                }
                unsafe { entry.write(branch.descriptor) };
                self.tree.layout.available[index / 64] &= !bit;
                page.exposure = Exposure::Root(Some(branch));
                Ok(())
            })?;
        local.inherited = Some(branch);
        Ok(())
    }

    /// Remove the local firmware loan before the independent tree can be
    /// returned for transfer. This operation never runs with a live successor.
    pub(super) fn release_predecessor(
        &mut self,
        mode: M::Mode,
    ) -> Result<(), TableError<M::Error>> {
        let local = self.scope.local_mut().map_err(|_| TableError::State)?;
        if !local.is_transferable() || !local.previous.is_current() {
            return Err(TableError::State);
        }
        self.tree
            .root
            .table
            .with_node(self.tree.root.id(), mode, |node, held| {
                let Node::Admitted(page) = node else {
                    return Err(TableError::State);
                };
                let Exposure::Root(loan) = page.exposure else {
                    return Err(TableError::State);
                };
                let Some(branch) = loan else { return Ok(()) };
                if local.previous.root() != Some(branch.original) {
                    return Err(TableError::Scope);
                }
                let entry = live_entry(page, held, branch.index)?;
                // A hardware traversal can set Accessed on this non-leaf.
                if unsafe { entry.read() } & !(1 << 5) != branch.descriptor & !(1 << 5) {
                    return Err(TableError::State);
                }
                unsafe { entry.write(0) };
                self.tree.layout.available[branch.index / 64] |= 1 << (branch.index % 64);
                page.exposure = Exposure::Root(None);
                Ok(())
            })?;
        local.inherited = None;
        Ok(())
    }
}
