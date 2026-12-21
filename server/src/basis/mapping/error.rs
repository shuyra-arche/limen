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
        utils::{identity::treaty::ReserveError, sync::treaty::TurnAcquireError},
    },
    metal::memory::mmu::{
        external::usage::Error as ExternalError, internal::LocalTableError, treaty::SwitchError,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Cage(crate::basis::cage::Error),
    Delivery(super::pager::delivery::Error),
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

impl Error {
    pub(super) fn reserve(error: ReserveError) -> Self {
        match error {
            ReserveError::IdentityExhausted => Self::Exhausted,
            _ => Self::Capacity,
        }
    }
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
