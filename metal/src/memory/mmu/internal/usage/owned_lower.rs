//! Local use of a second owned Lower, beneath the same retained Upper.
use super::{
    BorrowedBranch, Exposure, LocalTableError, Node, QualifiedRoot, SwitchError, TableError,
    TableId, TableMaterial, TableProgress, TableStore, Usage,
};
use crate::memory::mmu::internal::table::live_entry;

/// Borrow the original local owner until the target withdraws. This operation
/// cannot publish a Deck, admit a peer or independently transfer its root.
#[must_use]
pub struct LowerSwitch<'local, 'scope, M: TableMaterial>(Usage<'local, 'scope, M>);

impl<'scope, M: TableMaterial> Usage<'_, 'scope, M> {
    /// Retain this installed Lower and the exact continuity branch that it
    /// already borrows. Prepare a second owned root without writing controls.
    ///
    /// # Safety
    /// The same Upper owner keeps the exact high thunk, stack and vector
    /// live and immutable. In both roots the retained branch preserves all
    /// live low accesses after the walk reopens, and the target table writes
    /// are visible to this PE. Keep both original trees and the exclusive
    /// local control through confirmation and restoration.
    pub unsafe fn prepare_lower_successor(
        &mut self,
        table: &'static TableStore<M>,
        id: TableId,
        mode: M::Mode,
    ) -> Result<LowerSwitch<'_, 'scope, M>, LocalTableError<M::Error>> {
        let local = self.scope.local_mut()?;
        let current = local.confirmed().ok_or(SwitchError::Current)?;
        let original = current.root().ok_or(TableError::Scope)?;
        let borrowed =
            self.tree
                .root
                .table
                .with_node(self.tree.root.id(), mode, |node, held| {
                    let Node::Admitted(page) = node else {
                        return Err(TableError::State);
                    };
                    let Exposure::Root(Some(branch)) = page.exposure else {
                        return Err(TableError::Scope);
                    };
                    if local.previous.root() != Some(branch.original)
                        || page.physical().start() != original
                        || unsafe { live_entry(page, held, branch.index)?.read() }
                            != branch.descriptor
                    {
                        return Err(TableError::Scope);
                    }
                    Ok(BorrowedBranch { original, ..branch })
                })?;
        let (tree, next) = QualifiedRoot::freeze(table, id, mode, Some(borrowed), |root| {
            // The selected Arm provider prepares an owned Lower for both
            // local and peer use. This loan stays with the local owner.
            local.control.prepare_owned_peer(table.format, root)
        })?;
        let mut target = Usage::from_tree(tree, &mut *local.control, current, next);
        target
            .scope
            .local_mut()
            .expect("new local Lower")
            .owned_lower = true;
        Ok(LowerSwitch(target))
    }
}

impl<M: TableMaterial> LowerSwitch<'_, '_, M> {
    /// # Safety
    /// Continue the original pair's continuity and exclusive ownership.
    pub unsafe fn install(&mut self) -> Result<(), SwitchError> {
        unsafe { self.0.install() }
    }

    /// # Safety
    /// Exclude target users and retain both environments until readback.
    pub unsafe fn restore(&mut self) -> Result<(), SwitchError> {
        unsafe { self.0.restore() }
    }

    /// Reopen a never-installed or confirmed withdrawn target.
    pub fn finish(&mut self, mode: M::Mode) -> Result<(), TableError<M::Error>> {
        self.0.finish(mode)
    }

    /// # Safety
    /// Exclude all target users through native withdrawal and table return.
    pub unsafe fn advance_retirement(
        &mut self,
        mode: M::Mode,
    ) -> Result<TableProgress, LocalTableError<M::Error>> {
        unsafe { self.0.advance_retirement(mode) }
    }
}
