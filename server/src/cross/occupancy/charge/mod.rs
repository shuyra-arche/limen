//! The fixed-local execution charge and its original machine meter.
pub mod entry;
pub mod settlement;

use crate::{
    cross::execution::{DeadlineError, Error},
    metal::interrupt::treaty::StopFailure,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FundError {
    Execution(Error),
    Timer(StopFailure),
}

impl From<Error> for FundError {
    fn from(value: Error) -> Self {
        Self::Execution(value)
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
            DeadlineError::Execution(error) => Self::Execution(error),
            DeadlineError::Timer(error) => Self::Timer(error),
        }
    }
}
