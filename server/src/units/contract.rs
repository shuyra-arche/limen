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
    Delivery(super::delivery::Command),
    Submit(Handle),
    SignWait(Handle),
    Inspect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Contract {
    Cage = limen_treaty::units::delivery::CAGE as isize,
    Copy = limen_treaty::units::delivery::COPY as isize,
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
            Self::Delivery(_) | Self::Submit(_) | Self::Interrupt(_) | Self::Inspect => false,
        }
    }
}

impl Contract {
    pub(super) fn major(self) -> u16 {
        match self {
            Self::Interrupt => interrupt::MAJOR,
            Self::Cage | Self::Copy | Self::Execution | Self::Sign => 1,
        }
    }

    pub(crate) fn capture(
        self,
        request: &limen_treaty::routing::Request,
    ) -> Result<Operation, limen_treaty::units::RegisterError> {
        use limen_treaty::units::{communication::sign::Wait, execution::Submit};
        match self {
            Self::Cage | Self::Copy => {
                super::delivery::Command::register(self as u64, request).map(Operation::Delivery)
            }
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

    fn read_into(self, address: u64, out: &mut [u64]) -> Result<(), Self::Error>;
    fn read<const N: usize>(self, address: u64) -> Result<[u64; N], Self::Error>;
}

impl Contract {
    #[inline(never)]
    fn capture_delivery<I: Input>(
        self,
        start: u64,
        bytes: u64,
        input: I,
    ) -> Result<Operation, I::Error> {
        use limen_treaty::units::delivery::MAX_INPUT_WORDS;
        if bytes % 8 != 0 || bytes < 32 || bytes > MAX_INPUT_WORDS as u64 * 8 {
            return Err(RegisterError::Invalid.into());
        }
        let mut words = [0; MAX_INPUT_WORDS];
        let words = &mut words[..(bytes / 8) as usize];
        input.read_into(start, words)?;
        Ok(Operation::Delivery(super::delivery::Command::capture(
            self as u64,
            words,
        )?))
    }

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
        if matches!(self, Self::Cage | Self::Copy) && bytes != 16 {
            return self.capture_delivery(span.start, bytes, input);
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
