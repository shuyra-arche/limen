//! Rejection at the exact ordinary or native occupancy boundary.
use {
    crate::{
        basis::{mapping, room, unit},
        cross::continuation,
        utils::sync::treaty::TurnAcquireError,
    },
    metal::processor::treaty::DispatchError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    UnitNotLive,
    Protection,
    State,
    Unsupported,
    Unit(unit::Error),
    Room(room::Error),
    Nest(mapping::Error),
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
            room::Error::State => Self::State,
            room::Error::Unsupported => Self::Unsupported,
            other => Self::Room(other),
        }
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Capacity => Self::Capacity,
            unit::Error::IdentityExhausted => Self::IdentityExhausted,
            unit::Error::Gone => Self::Gone,
            unit::Error::NotLive => Self::UnitNotLive,
            other => Self::Unit(other),
        }
    }
}

impl From<continuation::Error> for Error {
    fn from(error: continuation::Error) -> Self {
        match error {
            continuation::Error::Acquire(error) => error.into(),
            continuation::Error::Room(error) => error.into(),
            continuation::Error::Unit(error) => error.into(),
            continuation::Error::Protection => Self::Protection,
            continuation::Error::Gone => Self::Gone,
            continuation::Error::Unsupported => Self::Unsupported,
        }
    }
}

impl From<mapping::Error> for Error {
    fn from(error: mapping::Error) -> Self {
        Self::Nest(error)
    }
}
