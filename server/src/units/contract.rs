//! Closed set of supported contracts for the resident service slots.
//! The selected route determines how already captured operands are interpreted.
pub(crate) use limen_treaty::units::RegisterError;
use limen_treaty::{
    model::Handle,
    routing::{Buffer, InspectRoute},
    units::communication::interrupt,
};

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

impl Operation {
    /// A wait attaches to the caller's Park and may arm before departure.
    /// Other operations can still commit after return withdrawal.
    pub(super) fn waits_on_caller(self) -> bool {
        match self {
            Self::SignWait(_) => true,
            Self::Submit(_) | Self::Interrupt(_) | Self::Inspect => false,
        }
    }
}

impl Contract {
    pub(super) fn major(self) -> u16 {
        match self {
            Self::Interrupt => interrupt::MAJOR,
            Self::Execution | Self::Sign => 1,
        }
    }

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

/// Entry supplies one bounded read after qualifying the original Route.
/// The contract selects the array length before consuming that read.
pub(crate) trait Input {
    type Error: From<RegisterError>;

    fn read<const N: usize>(self, address: u64) -> Result<[u64; N], Self::Error>;
}

impl Contract {
    pub(crate) fn capture_buffer<I: Input>(
        self,
        buffer: Buffer,
        input: I,
    ) -> Result<Operation, I::Error> {
        let span = buffer.range();
        let bytes = span.end - span.start;
        if self == Self::Interrupt && bytes == interrupt::REARM_BYTES {
            let words = input.read(span.start)?;
            return Ok(Operation::Interrupt(interrupt::Operation::capture_rearm(
                words,
            )?));
        }
        if bytes != core::mem::size_of_val(&InspectRoute::INPUT) as u64 {
            return Err(RegisterError::Invalid.into());
        }
        let words = input.read::<{ InspectRoute::INPUT.len() }>(span.start)?;
        match words[0] {
            0 => return Err(RegisterError::Invalid.into()),
            InspectRoute::OPERATION => (),
            _ => return Err(RegisterError::Unsupported.into()),
        }
        InspectRoute::capture(&words).map_err(|_| RegisterError::Invalid)?;
        Ok(Operation::Inspect)
    }
}

/// Resident material of admitted operations for this service set.
pub(super) type Obligation = super::communication::sign::AdmittedWait;

#[cfg(test)]
#[path = "../../tests/units/contract.rs"]
mod tests;
