//! Held authorization, supplied branch records and compact founding issues.

mod branch;
#[cfg(any(limen_cooperative, test))]
pub mod first_issue;
pub mod initial;
mod leaf;
mod record;

pub use branch::{
    BranchId, BranchRevoker, DirectSlot, HoldingAccess, HoldingLocator, PendId, RecordObservation,
    RecordSlot, StorageBorrow, Sweep,
};
#[cfg(any(limen_cooperative, test))]
pub(crate) use branch::{DeliveryMode, HOLDING_TURNS};
#[cfg(limen_cooperative)]
pub(crate) use branch::{Discovery, MAX_DEPTH, Registration, UseTarget};
#[cfg(limen_cooperative)]
pub(super) use branch::{
    ErasedHoldingRef, HoldingPosition, Installation, PositionAccess, PositionRef,
};
pub(crate) use leaf::LeafAuthorization;
use leaf::LeafSlot;
use record::Admission;
pub use record::Pend;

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
    #[cfg(limen_cooperative)]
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
