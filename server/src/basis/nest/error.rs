//! Value contracts for logical rejection and the original provider failures.

use {
    crate::{
        basis::{
            hold,
            material::{
                self,
                table::{MaterialError, TableError},
            },
            pend,
        },
        utils::sync::treaty::TurnAcquireError,
    },
    metal::memory::mmu::{
        external::usage::Error as ExternalError, internal::LocalTableError, treaty::SwitchError,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryError {
    Cage(crate::basis::cage::Error),
    Acquire(TurnAcquireError),
    Pend(pend::Error),
    Shut,
    Scope,
    Capacity,
    Busy,
    Gone,
    Exhausted,
}
impl From<crate::basis::cage::Error> for DeliveryError {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
}
impl From<TurnAcquireError> for DeliveryError {
    fn from(e: TurnAcquireError) -> Self {
        Self::Acquire(e)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Cage(crate::basis::cage::Error),
    Delivery(DeliveryError),
    Acquire(TurnAcquireError),
    Table(TableError),
    Switch(SwitchError),
    External(ExternalError),
    Cell(material::Error),
    Flat(hold::Error),
    Pend(pend::Error),
    Busy,
    Capacity,
    Conflict,
    Gone,
    Shut,
    Scope,
    State,
    Exhausted,
}

impl From<crate::basis::cage::Error> for Error {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<ExternalError> for Error {
    fn from(error: ExternalError) -> Self {
        match error {
            ExternalError::Scope => Self::Scope,
            ExternalError::State => Self::State,
            ExternalError::Exhausted => Self::Exhausted,
            native => Self::External(native),
        }
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<LocalTableError<MaterialError>> for Error {
    fn from(error: LocalTableError<MaterialError>) -> Self {
        match error {
            LocalTableError::Table(error) => Self::Table(error),
            LocalTableError::Switch(error) => Self::Switch(error),
        }
    }
}
