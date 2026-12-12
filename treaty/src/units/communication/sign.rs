//! Register Wait for one source without a deadline.

use crate::{model::Handle, routing::Request, units::RegisterError};

pub const CONTRACT: u64 = 0x1008;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wait(pub Handle);

impl Wait {
    pub const OPERATION: u64 = 4;

    pub const fn words(self) -> [u64; 4] {
        [Self::OPERATION, self.0.word(), 0, 0]
    }

    pub fn capture(request: &Request) -> Result<Self, RegisterError> {
        let (operation, [source, domain, deadline]) =
            request.register().map_err(|_| RegisterError::Invalid)?;
        if operation.get() != Self::OPERATION || domain != 0 || deadline != 0 {
            return Err(RegisterError::Unsupported);
        }
        Handle::from_word(source)
            .map(Self)
            .ok_or(RegisterError::Invalid)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancellation {
    Revoked,
    UnitEnded,
    Withdrawn,
    Explicit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Event,
    SourceShut,
    Cancelled(Cancellation),
}

impl Outcome {
    /// This Wait can only report source index zero and cannot time out.
    pub const fn decode(words: [u64; 2]) -> Option<Self> {
        Some(match words {
            [1, 0] => Self::Event,
            [2, 0] => Self::SourceShut,
            [4, 1] => Self::Cancelled(Cancellation::Revoked),
            [4, 2] => Self::Cancelled(Cancellation::UnitEnded),
            [4, 3] => Self::Cancelled(Cancellation::Withdrawn),
            [4, 4] => Self::Cancelled(Cancellation::Explicit),
            _ => return None,
        })
    }
}
