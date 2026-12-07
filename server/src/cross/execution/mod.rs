//! Coordinates the existing cooperative Unit, Room and machine handoff.

pub mod fault;
mod schedule;
pub(in crate::cross) mod wait;
pub use fault::end_page_fault;
pub use schedule::{Schedule, schedule};
pub use wait::{
    DeadlineError, DeadlineProgress, QueueRegistrations, QueueSource, TickSource, WaitProgress,
    WaitSet, WaitSource, service_deadlines, service_wait_deadlines, service_waits, stop_wait,
    stop_wait_with_permit, withdraw_wait,
};

use crate::{
    basis::{
        cage::Error as CageError,
        flat, nest, room,
        sign::{GrantError, TickError},
        unit,
    },
    metal::{
        processor::treaty::{self, ProcessorId},
        sync::treaty::TurnAcquireError,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    UnitNotLive,
    UnitNotEnding,
    UnitNotEnded,
    Protection,
    Timing,
    State,
    Unsupported,
    Denied,
    Source(crate::cross::holding::SourceError),
    Cage(CageError),
    Copy(crate::basis::copy::Error),
    Nest(nest::Error),
    Flat(flat::Error),
    Budget,
}

impl From<crate::cross::holding::unit::AuthorizationError> for Error {
    fn from(error: crate::cross::holding::unit::AuthorizationError) -> Self {
        use crate::cross::holding::unit::AuthorizationError;
        match error {
            AuthorizationError::Source(error) => Self::Source(error),
            AuthorizationError::Denied => Self::Denied,
        }
    }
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

impl From<crate::basis::copy::Error> for Error {
    fn from(error: crate::basis::copy::Error) -> Self {
        match error {
            crate::basis::copy::Error::Acquire(error) => error.into(),
            crate::basis::copy::Error::Scope | crate::basis::copy::Error::Rights => Self::Denied,
            crate::basis::copy::Error::Gone => Self::Gone,
            crate::basis::copy::Error::Busy => Self::Busy,
            other => Self::Copy(other),
        }
    }
}

impl From<TickError> for Error {
    fn from(error: TickError) -> Self {
        match error {
            TickError::Acquire(error) => error.into(),
            TickError::Shutting | TickError::Gone => Self::Gone,
            TickError::Capacity => Self::Capacity,
            TickError::IdentityExhausted => Self::IdentityExhausted,
            TickError::State => Self::State,
            TickError::Denied => Self::Denied,
        }
    }
}

impl From<GrantError> for Error {
    fn from(error: GrantError) -> Self {
        match error {
            GrantError::Tick(error) => error.into(),
            GrantError::Pend(error) => error.into(),
            GrantError::Cage(error) => error.into(),
            GrantError::Rights => Self::Denied,
        }
    }
}

impl From<CageError> for Error {
    fn from(error: CageError) -> Self {
        Self::Cage(error)
    }
}

impl From<nest::Error> for Error {
    fn from(error: nest::Error) -> Self {
        Self::Nest(error)
    }
}

impl From<flat::Error> for Error {
    fn from(error: flat::Error) -> Self {
        match error {
            flat::Error::Acquire(error) => error.into(),
            flat::Error::Capacity => Self::Capacity,
            flat::Error::Gone => Self::Gone,
            other => Self::Flat(other),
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
            unit::Error::NotEnding => Self::UnitNotEnding,
            unit::Error::NotEnded => Self::UnitNotEnded,
            unit::Error::MembersRemaining | unit::Error::Inspected => Self::Busy,
            unit::Error::Inspection(error) => error.into(),
            unit::Error::Custody | unit::Error::PageSize | unit::Error::WaitResult => Self::State,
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
            room::Error::Budget => Self::Budget,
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

pub(in crate::cross) fn check_funded_local() -> Result<ProcessorId, Error> {
    if !treaty::stop_ready() {
        return Err(Error::Protection);
    }
    treaty::try_current_processor().ok_or(Error::Protection)
}
