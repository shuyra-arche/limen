//! Held authorization, supplied branch records and compact founding issues.

mod branch;
#[cfg(any(limen_target, test))]
pub mod first_issue;
mod holding;
pub mod initial;
mod leaf;
mod record;
mod reference;

#[cfg(limen_target)]
pub(super) use branch::derive;
pub use branch::{BranchId, BranchRevoker, Sweep};
#[cfg(limen_target)]
pub(crate) use branch::{Discovery, MAX_DEPTH};
#[cfg(any(limen_target, test))]
pub(crate) use branch::{Registration, UseTarget};
pub use holding::HoldingAccess;
#[cfg(any(limen_target, test))]
pub(crate) use holding::{DeliveryMode, HOLDING_TURNS};
#[cfg(limen_target)]
pub(super) use holding::{
    ErasedHoldingRef, HoldingPosition, Installation, PositionAccess, PositionRef,
};
pub(crate) use leaf::LeafAuthorization;
use leaf::LeafSlot;
use record::Admission;
#[cfg(limen_target)]
pub(super) use record::RecordStorage;
pub use record::{DirectSlot, Pend, PendId, RecordSlot};
#[cfg(any(limen_target, test))]
pub(super) use reference::HoldingIdentity;
#[cfg(limen_target)]
pub(crate) use reference::WeakGrant;
pub use reference::{HoldingLocator, RecordObservation, StorageBorrow};

use crate::metal::{memory::allocator::treaty as allocator, sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Receiver,
    Installed,
    Revoked,
    Exhausted,
    Capacity,
    References,
    Protection,
    Source(allocator::Error),
    Acquire(TurnAcquireError),
    #[cfg(limen_target)]
    Pool(allocator::pool::Error),
}

impl From<allocator::Error> for Error {
    fn from(error: allocator::Error) -> Self {
        Self::Source(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
