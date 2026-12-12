//! Closed set of supported contracts for the resident service slots.
//! The selected route determines how already captured operands are interpreted.
pub(crate) use limen_treaty::units::RegisterError;
use limen_treaty::{model::Handle, routing::InspectRoute, units::communication::interrupt};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Interrupt(limen_treaty::units::communication::interrupt::Operation),
    Submit(Handle),
    SignWait(Handle),
    Inspect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Contract {
    Execution = limen_treaty::units::execution::CONTRACT as isize,
    Interrupt = limen_treaty::units::communication::interrupt::CONTRACT as isize,
    Sign = limen_treaty::units::communication::sign::CONTRACT as isize,
}

impl Contract {
    pub(crate) fn capture(
        self,
        request: &limen_treaty::routing::Request,
    ) -> Result<Operation, limen_treaty::units::RegisterError> {
        use limen_treaty::units::{communication::sign::Wait, execution::Submit};
        match self {
            Self::Execution => Submit::capture(request).map(|submit| Operation::Submit(submit.0)),
            Self::Interrupt => {
                limen_treaty::units::communication::interrupt::Operation::capture(request)
                    .map(Operation::Interrupt)
            }
            Self::Sign => Wait::capture(request).map(|wait| Operation::SignWait(wait.0)),
        }
    }
}

/// Appointed input extent. Entry copies it exactly once outside the Turn.
pub(crate) enum Capture {
    Header,
    Extended,
}

impl Contract {
    pub(crate) fn extent(self, bytes: u64) -> Result<Capture, RegisterError> {
        match (self, bytes) {
            (Self::Interrupt, interrupt::REARM_BYTES) => Ok(Capture::Extended),
            (_, 16) => Ok(Capture::Header),
            _ => Err(RegisterError::Invalid),
        }
    }
}

impl Capture {
    pub(crate) fn decode(self, words: &[u64]) -> Result<Operation, RegisterError> {
        match self {
            Self::Extended => interrupt::Operation::capture_rearm(
                words.try_into().map_err(|_| RegisterError::Invalid)?,
            )
            .map(Operation::Interrupt),
            Self::Header => {
                match words.first().copied() {
                    None | Some(0) => return Err(RegisterError::Invalid),
                    Some(InspectRoute::OPERATION) => (),
                    Some(_) => return Err(RegisterError::Unsupported),
                }
                InspectRoute::capture(words).map_err(|_| RegisterError::Invalid)?;
                Ok(Operation::Inspect)
            }
        }
    }
}

/// Resident material of admitted operations for this service set.
pub(super) type Obligation = super::communication::sign::AdmittedWait;
