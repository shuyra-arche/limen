//! Errors of the exact captured Fault and its original native resumption.
use {
    crate::{
        basis::{mapping, room, sign::DeadlineFailure, unit},
        utils::sync::treaty::TurnAcquireError,
    },
    metal::processor::treaty,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    Protection,
    Timing,
    State,
    Unsupported,
    Nest(mapping::Error),
    Unit(unit::Error),
    Room(room::Error),
}

impl From<crate::cross::continuation::Error> for Error {
    fn from(error: crate::cross::continuation::Error) -> Self {
        use crate::cross::continuation::Error as Continuation;
        match error {
            Continuation::Acquire(error) => error.into(),
            Continuation::Room(error) => error.into(),
            Continuation::Unit(error) => error.into(),
            Continuation::Protection => Self::Protection,
            Continuation::Gone => Self::Gone,
            Continuation::Unsupported => Self::Unsupported,
        }
    }
}

impl From<mapping::Error> for Error {
    fn from(error: mapping::Error) -> Self {
        Self::Nest(error)
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Capacity => Self::Capacity,
            unit::Error::IdentityExhausted => Self::IdentityExhausted,
            unit::Error::Gone => Self::Gone,
            unit::Error::MembersRemaining | unit::Error::Inspected => Self::Busy,
            other => Self::Unit(other),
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
            room::Error::Budget => Self::Room(error),
            room::Error::Timing => Self::Timing,
        }
    }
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

impl From<treaty::DispatchError> for Error {
    fn from(error: treaty::DispatchError) -> Self {
        match error {
            treaty::DispatchError::Bound | treaty::DispatchError::Busy => Self::Busy,
            treaty::DispatchError::Capacity => Self::Capacity,
            treaty::DispatchError::Context => Self::Protection,
            treaty::DispatchError::Gone => Self::Gone,
            treaty::DispatchError::Unsupported => Self::Unsupported,
        }
    }
}

impl From<DeadlineFailure> for Error {
    fn from(error: DeadlineFailure) -> Self {
        match error {
            DeadlineFailure::Capacity => Self::Capacity,
            DeadlineFailure::IdentityExhausted => Self::IdentityExhausted,
            DeadlineFailure::Gone => Self::Gone,
            DeadlineFailure::NotDue | DeadlineFailure::AlreadyDue => Self::State,
        }
    }
}
