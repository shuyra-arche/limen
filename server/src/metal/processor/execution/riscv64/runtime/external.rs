//! A native User external capture tied to its exact original PLIC receiver.

use crate::metal::{
    interrupt::{
        riscv64::external::plic::{Claim, Failure, Receiver},
        treaty::{ClaimId, HardwareClaim, Receive},
    },
    processor::execution::runtime::RuntimeTrap,
};

use super::{
    capture::EXTERNAL_CAUSE,
    user::{UserCapture, UserContinuation, UserError, UserReport, UserSource},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserExternalError {
    Source,
    Native(UserError),
    Controller(Failure),
}

/// An already-pending controller hint belongs to its original ordinary
/// service; there is no native User frame to attribute to that hint.
pub(super) enum ExternalEntryError {
    Pending,
    Rejected(UserExternalError),
}

pub enum UserExternalReturn<'run, 'scope, 'access, 'storage, 'tree> {
    External(UserPlicCapture<'run, 'scope, 'access, 'storage, 'tree>),
    Trap(UserCapture),
}

#[must_use]
pub struct UserPlicCapture<'run, 'scope, 'access, 'storage, 'tree> {
    receiver: &'run mut Receiver<'scope, 'access, 'storage, 'tree>,
    pub(super) capture: UserCapture,
    pub(super) original: Option<ClaimId>,
}

#[must_use]
pub struct UserExternalCapture {
    pub(super) capture: UserCapture,
    pub(super) claim: ClaimId,
}

impl UserExternalCapture {
    pub fn report(&self) -> UserReport {
        self.capture.report()
    }

    pub fn claim(&self) -> ClaimId {
        self.claim
    }

    pub fn resume(self) -> Result<UserContinuation, UserError> {
        self.capture.resume_interrupt()
    }
}

impl<'access, 'storage, 'tree> UserPlicCapture<'_, '_, 'access, 'storage, 'tree> {
    pub fn report(&self) -> UserReport {
        self.capture.report()
    }

    /// Reborrow this capture's retained claim, or perform its only successful
    /// receive. Claim retains hardware custody on a failed device settlement.
    pub fn claim(&mut self) -> Result<Option<Claim<'_, 'access, 'storage, 'tree>>, Failure> {
        if let Some(original) = self.original {
            return match self.receiver.pending_claim()? {
                Some(claim) if claim.identity() == original => Ok(Some(claim)),
                _ => Err(Failure::Busy),
            };
        }
        let claim = self.receiver.receive()?;
        self.original = claim.as_ref().map(HardwareClaim::identity);
        Ok(claim)
    }

    /// With the original receiver exclusively retained, the recorded claim
    /// can disappear only after its exact platform-accepted completion.
    pub fn settle(self) -> Result<UserExternalCapture, (Self, Failure)> {
        let Some(claim) = self.original else {
            return Err((self, Failure::Busy));
        };
        let done = self
            .receiver
            .pending_claim()
            .map(|pending| pending.is_none());
        match done {
            Ok(true) => Ok(UserExternalCapture {
                capture: self.capture,
                claim,
            }),
            Ok(false) => Err((self, Failure::Busy)),
            Err(error) => Err((self, error)),
        }
    }
}

impl RuntimeTrap {
    /// Open one User window on an already appointed local PLIC Context.
    /// Appoint the enabled receiver only after the caller's masked Room
    /// entry gate. The controller owner retains its configuration afterwards.
    ///
    /// # Safety
    /// The caller meets enter_user's exact authorization and mapping
    /// contract. The bound controller and original route remain usable
    /// until every accepted claim settles, including unexpected claims.
    pub unsafe fn enter_user_for_plic<'run, 'scope, 'access, 'storage, 'tree>(
        &'static self,
        continuation: UserContinuation,
        receiver: &'run mut Receiver<'scope, 'access, 'storage, 'tree>,
    ) -> Result<
        UserExternalReturn<'run, 'scope, 'access, 'storage, 'tree>,
        (UserContinuation, UserExternalError),
    > {
        unsafe { self.enter_user_external(continuation, receiver) }.map_err(|(frame, known)| {
            (
                frame,
                match known {
                    ExternalEntryError::Pending => UserExternalError::Controller(Failure::Busy),
                    ExternalEntryError::Rejected(error) => error,
                },
            )
        })
    }

    pub(super) unsafe fn enter_user_external<'run, 'scope, 'access, 'storage, 'tree>(
        &'static self,
        continuation: UserContinuation,
        receiver: &'run mut Receiver<'scope, 'access, 'storage, 'tree>,
    ) -> Result<
        UserExternalReturn<'run, 'scope, 'access, 'storage, 'tree>,
        (UserContinuation, ExternalEntryError),
    > {
        if !self.material.sources.external() {
            return Err((
                continuation,
                ExternalEntryError::Rejected(UserExternalError::Source),
            ));
        }
        if let Err(error) = before_window(receiver) {
            return Err((continuation, error));
        }
        let capture = unsafe { self.capture_user(continuation, UserSource::EXTERNAL) }.map_err(
            |(original, error)| {
                (
                    original,
                    ExternalEntryError::Rejected(UserExternalError::Native(error)),
                )
            },
        )?;
        Ok(captured(receiver, capture))
    }
}

pub(super) fn before_window(receiver: &Receiver<'_, '_, '_, '_>) -> Result<(), ExternalEntryError> {
    match receiver.user_window_pending() {
        Ok(false) => Ok(()),
        Ok(true) => Err(ExternalEntryError::Pending),
        Err(error) => Err(ExternalEntryError::Rejected(UserExternalError::Controller(
            error,
        ))),
    }
}

pub(super) fn captured<'run, 'scope, 'access, 'storage, 'tree>(
    receiver: &'run mut Receiver<'scope, 'access, 'storage, 'tree>,
    capture: UserCapture,
) -> UserExternalReturn<'run, 'scope, 'access, 'storage, 'tree> {
    if capture.report().cause == EXTERNAL_CAUSE {
        UserExternalReturn::External(UserPlicCapture {
            receiver,
            capture,
            original: None,
        })
    } else {
        UserExternalReturn::Trap(capture)
    }
}
