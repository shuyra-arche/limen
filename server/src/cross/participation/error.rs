//! Refusal to establish participation by the actual local Executor.

use {
    crate::{basis::room, utils::sync::treaty::TurnAcquireError},
    metal::processor::treaty::DispatchError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    Protection,
    Unsupported,
    Room(room::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Acquire(error),
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Protection,
        }
    }
}

impl From<DispatchError> for Error {
    fn from(error: DispatchError) -> Self {
        match error {
            DispatchError::Bound | DispatchError::Busy => Self::Busy,
            DispatchError::Capacity => Self::Capacity,
            DispatchError::Context => Self::Protection,
            DispatchError::Gone => Self::Gone,
            DispatchError::Unsupported => Self::Unsupported,
        }
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Acquire(error) => error.into(),
            room::Error::Dispatcher(error) => error.into(),
            room::Error::Busy => Self::Busy,
            room::Error::Capacity => Self::Capacity,
            room::Error::IdentityExhausted => Self::IdentityExhausted,
            room::Error::Gone => Self::Gone,
            room::Error::Unsupported => Self::Unsupported,
            other => Self::Room(other),
        }
    }
}
