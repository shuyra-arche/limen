//! Interrupt 2.0. Identities are observations, never authority.
use crate::{model::Handle, routing::Request, units::RegisterError};

pub const CONTRACT: u64 = 0x100b;
pub const MAJOR: u16 = 2;
pub const REARM_BYTES: u64 = 48;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Bind(Handle, Handle),
    Unbind(Handle, [u64; 2]),
    Rearm(Handle, [u64; 2], u64),
    InspectBinding(Handle, [u64; 2]),
    InspectProgramming(Handle, [u64; 2]),
}

impl Operation {
    pub fn role(self) -> Handle {
        match self {
            Self::Bind(h, _)
            | Self::Unbind(h, _)
            | Self::Rearm(h, ..)
            | Self::InspectBinding(h, _)
            | Self::InspectProgramming(h, _) => h,
        }
    }

    pub fn register(self) -> Option<[u64; 4]> {
        Some(match self {
            Self::Bind(h, t) => [1, h.word(), t.word(), 0],
            Self::Unbind(h, [lo, hi]) => [2, h.word(), lo, hi],
            Self::Rearm(..) => return None,
            Self::InspectBinding(h, [lo, hi]) => [4, h.word(), lo, hi],
            Self::InspectProgramming(h, [lo, hi]) => [5, h.word(), lo, hi],
        })
    }

    pub fn rearm_words(self) -> Option<[u64; 6]> {
        let Self::Rearm(h, [lo, hi], round) = self else {
            return None;
        };
        Some([3, 0, h.word(), lo, hi, round])
    }

    pub fn capture(request: &Request) -> Result<Self, RegisterError> {
        let (operation, [role, lo, hi]) = request.register().map_err(|_| RegisterError::Invalid)?;
        let h = Handle::from_word(role).ok_or(RegisterError::Invalid)?;
        if [lo, hi] == [0, 0] {
            return Err(RegisterError::Invalid);
        }
        match operation.get() {
            1 if hi == 0 => Ok(Self::Bind(
                h,
                Handle::from_word(lo).ok_or(RegisterError::Invalid)?,
            )),
            1 => Err(RegisterError::Invalid),
            2 => Ok(Self::Unbind(h, [lo, hi])),
            4 => Ok(Self::InspectBinding(h, [lo, hi])),
            5 => Ok(Self::InspectProgramming(h, [lo, hi])),
            _ => Err(RegisterError::Unsupported),
        }
    }

    pub fn capture_rearm([op, flags, h, lo, hi, round]: [u64; 6]) -> Result<Self, RegisterError> {
        if op != 3 {
            return Err(RegisterError::Unsupported);
        }
        if flags != 0 || [lo, hi] == [0, 0] {
            return Err(RegisterError::Invalid);
        }
        Ok(Self::Rearm(
            Handle::from_word(h).ok_or(RegisterError::Invalid)?,
            [lo, hi],
            round,
        ))
    }
}
