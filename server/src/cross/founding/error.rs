//! Failures of forming the original Unit and its initial bindings.

use crate::{
    basis::{cage, mapping, room, unit},
    cross::continuation,
    utils::sync::treaty::TurnAcquireError,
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
    Cage(cage::Error),
    Issue(unit::founding::IssueError),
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

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Acquire(error) => error.into(),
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

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<mapping::Error> for Error {
    fn from(error: mapping::Error) -> Self {
        Self::Nest(error)
    }
}
