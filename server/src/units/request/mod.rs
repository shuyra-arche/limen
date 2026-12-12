//! Provider-owned request storage and the public relationship's local rules.
mod receipt;
mod record;
mod route;

pub use crate::basis::pend::pair::ReceiptRights;
pub(crate) use record::{
    AdmittedWait, Decision, History, Incoming, Observed, Operation, RecallWait, Rejection,
    WaitTarget,
};
pub(crate) use route::{Contract, PreparedRoute, Provision, RouteRef};
pub use route::{Grant, RouteAccess, RouteId, RouteSlot};

use crate::{
    basis::{cage, pend, unit},
    utils::sync::treaty::TurnAcquireError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cage(cage::Error),
    Pend(pend::Error),
    Unit(unit::Error),
    Denied,
    Protection,
    IdentityExhausted,
    Unsupported,
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}
impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}
impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}
