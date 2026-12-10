//! Expose only to the native verification crate its unconfirmed dispatch.
#![cfg(any(target_arch = "riscv64", target_arch = "x86_64", target_arch = "aarch64"))]

use super::{PeerDispatch, SwitchError};

impl PeerDispatch<'_, '_> {
    /// Issue the actual native write without settling the original receipt.
    ///
    /// # Safety
    /// Keep both original roots, the shared stack and the occupied Unit live
    /// until the same dispatcher drives the pending installation or restore.
    pub unsafe fn issue_for_verification(&mut self) -> Result<(), SwitchError> {
        if !self.local.prepared_peer(self.occupancy) {
            return Err(SwitchError::Current);
        }
        unsafe { self.installation.issue_for_verification() }
    }
}
