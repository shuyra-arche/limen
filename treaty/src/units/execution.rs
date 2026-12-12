use crate::{model::Handle, routing::Request};

use super::RegisterError;

pub const CONTRACT: u64 = 0x1001;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Submit(pub Handle);

impl Submit {
    pub const OPERATION: u64 = 4;

    pub const fn words(self) -> [u64; 4] {
        [Self::OPERATION, self.0.word(), 0, 0]
    }

    pub fn capture(request: &Request) -> Result<Self, RegisterError> {
        let (operation, [unit, reserved0, reserved1]) =
            request.register().map_err(|_| RegisterError::Invalid)?;
        if operation.get() != Self::OPERATION {
            return Err(RegisterError::Unsupported);
        }
        if reserved0 != 0 || reserved1 != 0 {
            return Err(RegisterError::Invalid);
        }
        Handle::from_word(unit)
            .map(Self)
            .ok_or(RegisterError::Invalid)
    }
}
