//! Kernel-provided operations and their shared request rules.

pub mod arguments;
pub mod communication;
pub(crate) mod contract;
pub mod delivery;
pub(crate) mod dispatch;
pub mod execution;
pub mod loader;
pub mod request;

use crate::{
    basis::{room, unit},
    utils::sync::treaty::TurnAcquireError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchError {
    Route(request::Error),
    Room(room::Error),
    Unit(unit::Error),
    Acquire(TurnAcquireError),
    WrongDispatcher,
    Sign(crate::basis::sign::GrantError),
    WaitState,
}

impl From<crate::basis::sign::WaitError> for DispatchError {
    fn from(_: crate::basis::sign::WaitError) -> Self {
        Self::WaitState
    }
}

impl From<request::Error> for DispatchError {
    fn from(error: request::Error) -> Self {
        Self::Route(error)
    }
}
impl From<room::Error> for DispatchError {
    fn from(error: room::Error) -> Self {
        Self::Room(error)
    }
}
impl From<unit::Error> for DispatchError {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}
impl From<TurnAcquireError> for DispatchError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
