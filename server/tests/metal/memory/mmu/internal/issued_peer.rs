//! Leave the actual native write pending until its original owner resumes.
use super::{Acquire, CLAIMED, SharedInstallation, SwitchError};

impl SharedInstallation<'_, '_, '_> {
    /// # Safety
    /// Maintain the same original translation scope and continuity as Install.
    pub(crate) unsafe fn issue_for_verification(&mut self) -> Result<(), SwitchError> {
        if self.peer.stage.load(Acquire) != CLAIMED || self.peer.closing() || self.installed {
            return Err(SwitchError::Current);
        }
        let target = self.peer.target();
        unsafe { self.control.issue_installation(self.previous, target) }?;
        assert_eq!(self.control.pending(), Some((self.previous, target)));
        assert_eq!(self.control.current(), None);
        Ok(())
    }
}
