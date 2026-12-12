//! Joint delivery between the original FIFO and the exact receiving Cage.

mod payload;
mod producer;
mod pull;
mod retirement;
mod service;
pub use payload::{read_payload, select_payload};
pub use service::ServiceProgress;

/// A FIFO whose outstanding Pull retains its exact Cage destination.
use crate::basis::copy::Queue;

use super::holding::SourceError;
use crate::{
    basis::{cage, copy, pend},
    utils::sync::treaty::TurnAcquireError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Copy(copy::Error),
    Cage(cage::Error),
    Continuation(crate::cross::continuation::Error),
}

impl From<crate::cross::continuation::Error> for Error {
    fn from(error: crate::cross::continuation::Error) -> Self {
        Self::Continuation(error)
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<copy::Error> for Error {
    fn from(error: copy::Error) -> Self {
        Self::Copy(error)
    }
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}
impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Copy(error.into())
    }
}
