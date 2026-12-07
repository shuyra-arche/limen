//! The fixed-local execution charge and its original machine meter.
pub mod entry;
pub mod settlement;

use crate::{
    basis::{room, unit},
    cross::{continuation, execution::DeadlineError},
    metal::{interrupt::treaty::StopFailure, sync::treaty::TurnAcquireError},
};

/// Refusal at the original funded machine or Room transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    Protection,
    Timing,
    State,
    Unsupported,
    Budget,
    Occupancy(super::Error),
}

impl From<super::Error> for Reason {
    fn from(error: super::Error) -> Self {
        match error {
            super::Error::Acquire(error) => Self::Acquire(error),
            super::Error::Busy => Self::Busy,
            super::Error::Capacity => Self::Capacity,
            super::Error::IdentityExhausted => Self::IdentityExhausted,
            super::Error::Gone => Self::Gone,
            super::Error::Protection => Self::Protection,
            super::Error::State => Self::State,
            super::Error::Unsupported => Self::Unsupported,
            other => Self::Occupancy(other),
        }
    }
}

impl From<room::Error> for Reason {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Timing => Self::Timing,
            room::Error::Budget => Self::Budget,
            other => super::Error::from(other).into(),
        }
    }
}

impl From<TurnAcquireError> for Reason {
    fn from(error: TurnAcquireError) -> Self {
        super::Error::from(error).into()
    }
}

impl From<continuation::Error> for Reason {
    fn from(error: continuation::Error) -> Self {
        super::Error::from(error).into()
    }
}

impl From<unit::Error> for Reason {
    fn from(error: unit::Error) -> Self {
        super::Error::from(error).into()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FundError {
    Execution(Reason),
    Timer(StopFailure),
    /// The original Sign deadline service, independent of the current charge.
    Deadline(crate::cross::execution::Error),
}

impl From<Reason> for FundError {
    fn from(value: Reason) -> Self {
        Self::Execution(value)
    }
}

impl From<super::Error> for FundError {
    fn from(error: super::Error) -> Self {
        Self::Execution(error.into())
    }
}

impl From<StopFailure> for FundError {
    fn from(value: StopFailure) -> Self {
        Self::Timer(value)
    }
}

impl From<DeadlineError<StopFailure>> for FundError {
    fn from(value: DeadlineError<StopFailure>) -> Self {
        match value {
            DeadlineError::Execution(error) => Self::Deadline(error),
            DeadlineError::Timer(error) => Self::Timer(error),
        }
    }
}
