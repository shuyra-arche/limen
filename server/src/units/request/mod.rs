//! Provider-owned request storage and the public relationship's local rules.
mod admission;
mod delivery;
mod inspect;
mod provider;
mod receipt;
mod record;
mod route;
#[cfg(limen_target)]
mod startup;

pub use super::DispatchError;
pub(crate) use super::contract::{Contract, Operation};
pub use crate::basis::pend::pair::ReceiptRights;
pub(super) use admission::Admission;
pub use provider::{RouteTarget, Routes};
pub(super) use provider::{reject_cage, reject_pend};
pub(crate) use receipt::ReceiptReply;
pub(crate) use record::{Decision, History, Incoming, RecallWait, Rejection};
pub use route::{Grant, RouteAccess, RouteId, RouteSlot};
pub(crate) use route::{PreparedRoute, Provision, RouteRef};
#[cfg(limen_target)]
pub use startup::FirstUser;
#[cfg(limen_target)]
pub use startup::StartupRoute;
#[cfg(limen_target)]
pub(crate) use startup::{first_kernel, install_first};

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
