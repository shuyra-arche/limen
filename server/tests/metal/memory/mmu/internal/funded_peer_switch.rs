//! Native verification borrows the existing control of a clean shared root.

#![cfg(target_arch = "riscv64")]

use super::*;
use crate::metal::{
    memory::mmu::internal::{LocalTableError, QualifiedRoot},
    sync::treaty::TurnMode,
};

impl<'scope> SharedInstallation<'_, '_, 'scope> {
    /// The fixture holds the original peer and both working trees, and the
    /// publisher does not edit or close this peer during the exclusive borrow.
    pub unsafe fn bind_funded_successor_for_verification<'local, M: TableMaterial>(
        &'local mut self,
        root: QualifiedRoot<M>,
        mode: TurnMode,
    ) -> Result<Usage<'local, 'scope, M>, (QualifiedRoot<M>, LocalTableError<M::Error>)> {
        if self.installed_target().is_none()
            || self.peer.closing()
            || self.peer.fence.load(Acquire) != CLEAN
        {
            return Err((root, SwitchError::Current.into()));
        }
        root.bind_selected(
            &mut *self.control,
            mode,
            LocalContext::prepare_owned_successor,
        )
        .map_err(|(root, _, error)| (root, error))
    }
}
