//! An appointed User window on the original supervisor software reception.

use crate::interrupt::treaty::reception::supervisor;
use crate::{
    interrupt::treaty::reception::ipi::{Error as ReceptionError, Receiver},
    processor::execution::runtime::RuntimeTrap,
};

use super::user::{UserCapture, UserContinuation, UserError, UserReport, UserSource};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserIpiError {
    Source,
    Native(UserError),
    Reception(ReceptionError),
}

impl From<UserError> for UserIpiError {
    fn from(error: UserError) -> Self {
        Self::Native(error)
    }
}

impl From<ReceptionError> for UserIpiError {
    fn from(error: ReceptionError) -> Self {
        Self::Reception(error)
    }
}

/// A preexisting doorbell is ordinary mailbox work, never a native
/// User-origin capture. Appointed callers need this distinction.
pub(super) enum SoftwareEntryError {
    Pending,
    Rejected(UserIpiError),
}

impl From<UserError> for SoftwareEntryError {
    fn from(error: UserError) -> Self {
        Self::Rejected(error.into())
    }
}

impl From<ReceptionError> for SoftwareEntryError {
    fn from(error: ReceptionError) -> Self {
        Self::Rejected(error.into())
    }
}

/// Until closure is confirmed, the original receiver and User frame stay
/// together. Observing a trap alone does not grant a new User continuation.
#[must_use]
pub struct UserIpiCapture<'receiver> {
    pub(super) receiver: &'receiver mut Receiver,
    pub(super) capture: UserCapture,
}

pub enum UserIpiReturn {
    Software(UserSoftwareCapture),
    Trap(UserCapture),
}

/// The original frame after the local SSIP was actually acknowledged. The
/// coalescing doorbell does not identify an SBI issuer or a mailbox record.
#[must_use]
pub struct UserSoftwareCapture(UserCapture);

impl UserSoftwareCapture {
    pub fn report(&self) -> UserReport {
        self.0.report()
    }

    /// Retain the exact PC, stack and integer registers. The caller must
    /// revalidate the live Unit and Room before entering User again.
    pub fn resume(self) -> Result<UserContinuation, UserError> {
        self.0.resume_interrupt()
    }
}

impl UserIpiCapture<'_> {
    pub fn report(&self) -> UserReport {
        self.capture.report()
    }

    /// Confirm masking on the original local receiver. Clear its hint only
    /// for this actual User software trap; a synchronous trap leaves any
    /// concurrently published notification pending. A reasserted hint is
    /// unresolved and leaves the owner with the original capture and receiver.
    pub fn settle(self) -> Result<UserIpiReturn, (Self, ReceptionError)> {
        if let Err(error) = self.receiver.mask() {
            return Err((self, error));
        }
        if supervisor::decode(self.report().cause) != Some(supervisor::Cause::Software) {
            return Ok(UserIpiReturn::Trap(self.capture));
        }
        if let Err(error) = self.receiver.acknowledge() {
            return Err((self, error));
        }
        Ok(UserIpiReturn::Software(UserSoftwareCapture(self.capture)))
    }
}

impl RuntimeTrap {
    /// Take one User step with only the original local software line open.
    /// Rejected entry returns its unentered frame. Any receiver reported
    /// unconfirmed must be checked before another entry.
    ///
    /// # Safety
    /// The caller meets enter_user's exact authorization and mapping
    /// contract. The original mailbox owner appoints this receiver and
    /// retains responsibility for all published work, even on a failed
    /// entry or a return that did not acknowledge the hint. The returned
    /// capture must be settled before reentry or reuse of this receiver.
    pub unsafe fn enter_user_for_ipi<'receiver>(
        &'static self,
        continuation: UserContinuation,
        receiver: &'receiver mut Receiver,
    ) -> Result<UserIpiCapture<'receiver>, (UserContinuation, UserIpiError)> {
        unsafe { self.enter_user_software(continuation, receiver) }.map_err(|(frame, error)| {
            (
                frame,
                match error {
                    SoftwareEntryError::Pending => UserIpiError::Source,
                    SoftwareEntryError::Rejected(error) => error,
                },
            )
        })
    }

    pub(super) unsafe fn enter_user_software<'receiver>(
        &'static self,
        continuation: UserContinuation,
        receiver: &'receiver mut Receiver,
    ) -> Result<UserIpiCapture<'receiver>, (UserContinuation, SoftwareEntryError)> {
        if let Err(error) = self.check_user(&continuation, UserSource::MASKED) {
            return Err((continuation, error.into()));
        }
        if !self.material.sources.software() {
            return Err((
                continuation,
                SoftwareEntryError::Rejected(UserIpiError::Source),
            ));
        }
        if let Err(error) = open(receiver) {
            return Err((continuation, error));
        }
        match unsafe { self.capture_user(continuation, UserSource::SOFTWARE) } {
            Ok(capture) => Ok(UserIpiCapture { receiver, capture }),
            Err((continuation, error)) => Err((
                continuation,
                receiver.mask().err().map_or(error.into(), Into::into),
            )),
        }
    }
}

pub(super) fn open(receiver: &mut Receiver) -> Result<(), SoftwareEntryError> {
    if receiver.pending()? {
        return Err(SoftwareEntryError::Pending);
    }
    receiver
        .open()
        .map_err(|error| receiver.mask().err().unwrap_or(error).into())
}
