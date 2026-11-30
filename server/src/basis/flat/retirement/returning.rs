//! Continue the original DELETE Cell return after logical withdrawal.

use super::super::{Error, TurnMode, TurnWorkspace};
use super::FlatDelete;
use crate::{
    basis::cell::{AccessCursor, CellId},
    metal::memory::allocator::treaty::Retired,
};

/// The original DELETE's controlled view of its one Cell return position.
#[derive(Clone, Copy)]
pub struct FlatReturn(pub(super) FlatDelete);

impl FlatReturn {
    pub fn observe(self) -> Result<Option<CellId>, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        self.0.plan(&mut plan);
        let returning = &self.0.owner.returning;
        returning.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            self.0.record(held)?;
            Ok(returning.observe_locked(held))
        })?
    }

    pub fn closed_accesses(self, id: CellId) -> Result<AccessCursor, Error> {
        if self.observe()? != Some(id) {
            return Err(Error::Scope);
        }
        // The exact CellId is never reused, even if the return slot is
        // settled concurrently before acquiring its Cell discovery cursor.
        Ok(self.0.owner.returning.closed_accesses(id)?)
    }

    /// Transfer the original physical return token after accesses settle.
    /// Source accounting is the separate owner's obligation thereafter.
    ///
    /// # Safety
    /// Preserve the original working mapping through this transfer.
    pub unsafe fn retire(
        self,
        id: CellId,
        receiver: &mut Option<Retired>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if self.observe()? != Some(id) {
            return Err(Error::Scope);
        }
        let returning = &self.0.owner.returning;
        let slot = returning.slot(id)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        self.0.plan(&mut plan);
        returning.plan(&mut plan);
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.0.record(held)?;
            Ok(unsafe { returning.retire_locked(held, slot, id, receiver) }?)
        })?
    }
}
