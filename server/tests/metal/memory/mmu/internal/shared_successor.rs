//! Exercise the existing x86 borrowed-branch contract over a confirmed Usage.
use core::ptr::NonNull;

use super::{LocalTableError, SwitchError, TableId, TableMaterial, TableStore, TurnMode, Usage};

impl<'scope, M: TableMaterial> Usage<'_, 'scope, M> {
    /// # Safety
    /// The exact preceding root, its admitted shared subtree, and both
    /// working environments remain live until the returned use settles.
    pub unsafe fn prepare_shared_successor(
        &mut self,
        table: &'static TableStore<M>,
        id: TableId,
        original: NonNull<u64>,
        index: usize,
        mode: TurnMode,
    ) -> Result<Usage<'_, 'scope, M>, LocalTableError<M::Error>> {
        let local = self.scope.local_mut()?;
        local.confirmed().ok_or(SwitchError::Current)?;
        unsafe { Usage::prepare_shared(table, id, &mut *local.control, original, index, mode) }
    }
}
