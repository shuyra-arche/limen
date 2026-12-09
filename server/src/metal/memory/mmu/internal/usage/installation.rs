//! The original processor's control, before, during and after a root switch.

#[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
use super::BorrowedBranch;
use super::{Context, LocalContext, SwitchError};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Phase {
    #[cfg(all(limen_target, target_arch = "x86_64"))]
    AwaitingPredecessor,
    #[cfg(all(limen_target, target_arch = "x86_64"))]
    BorrowingPredecessor,
    Prepared,
    Installing,
    Installed,
    Restoring,
    Restored,
}

pub(super) struct Installation<'control, 'scope> {
    pub(super) control: &'control mut LocalContext<'scope>,
    pub(super) previous: Context,
    pub(super) next: Context,
    pub(super) phase: Phase,
    // Projection of the immutable continuation loan for this local use.
    // The table exposure still owns the physical descriptor and its release.
    #[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub(super) inherited: Option<BorrowedBranch>,
    #[cfg(all(limen_target, target_arch = "aarch64"))]
    pub(super) owned_lower: bool,
}

impl<'control, 'scope> Installation<'control, 'scope> {
    pub(super) fn prepare(
        control: &'control mut LocalContext<'scope>,
        previous: Context,
        next: Context,
    ) -> Self {
        Self {
            control,
            previous,
            next,
            phase: Phase::Prepared,
            #[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
            inherited: None,
            #[cfg(all(limen_target, target_arch = "aarch64"))]
            owned_lower: false,
        }
    }

    pub(super) fn confirmed(&self) -> Option<Context> {
        (self.phase == Phase::Installed
            && self.control.current() == Some(self.next)
            && self.next.is_current())
        .then_some(self.next)
    }

    pub(super) fn is_transferable(&self) -> bool {
        matches!(self.phase, Phase::Prepared | Phase::Restored)
    }

    /// Called under the original owner admission gate. No machine write yet.
    pub(super) fn claim_step(&mut self, open: bool) {
        self.phase = match self.phase {
            #[cfg(all(limen_target, target_arch = "x86_64"))]
            Phase::AwaitingPredecessor if open => Phase::BorrowingPredecessor,
            #[cfg(all(limen_target, target_arch = "x86_64"))]
            Phase::AwaitingPredecessor => Phase::Prepared,
            Phase::Prepared if open => Phase::Installing,
            Phase::Installed if !open => Phase::Restoring,
            phase => phase,
        };
    }

    /// Keep every possibly issued write at its original processor.
    pub(super) unsafe fn install(&mut self) -> Result<(), SwitchError> {
        if !matches!(self.phase, Phase::Prepared | Phase::Installing) {
            return Err(SwitchError::Current);
        }
        self.phase = Phase::Installing;
        unsafe { self.switch(self.previous, self.next) }?;
        self.phase = Phase::Installed;
        Ok(())
    }

    /// The tree owner has already excluded users and unfinished edits.
    pub(super) unsafe fn restore(&mut self) -> Result<(), SwitchError> {
        if !matches!(self.phase, Phase::Installed | Phase::Restoring) {
            return Err(SwitchError::Current);
        }
        self.phase = Phase::Restoring;
        unsafe { self.switch(self.next, self.previous) }?;
        self.phase = Phase::Restored;
        Ok(())
    }

    unsafe fn switch(&mut self, from: Context, to: Context) -> Result<(), SwitchError> {
        let installed = match self.control.pending() {
            Some(pair) if pair == (from, to) => unsafe { self.control.retry() }?,
            Some(_) => return Err(SwitchError::Unconfirmed),
            #[cfg(all(limen_target, target_arch = "aarch64"))]
            None if self.owned_lower => unsafe { self.control.install_owned_lower(from, to) }?,
            None => unsafe { self.control.install(from, to) }?,
        };
        if installed.previous() != from || installed.installed() != to {
            return Err(SwitchError::Unconfirmed);
        }
        Ok(())
    }
}
