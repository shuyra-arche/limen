//! Held authorization, supplied branch records and compact founding issues.

mod branch;
pub mod first_issue;
mod holding;
pub mod initial;
mod leaf;
mod record;
mod reference;

#[cfg(any(limen_target, test))]
pub(crate) use branch::Registration;
pub(crate) use branch::UseTarget;
#[cfg(limen_target)]
pub(super) use branch::derive;
pub use branch::{BranchId, BranchRevoker, Sweep};
#[cfg(limen_target)]
pub(crate) use branch::{Discovery, MAX_DEPTH, PreparedUse};
#[cfg(limen_target)]
pub(crate) use branch::{ShutBranch, ShutObservation};
#[cfg(limen_target)]
pub use branch::{ShutPermit, SweepProgress};
pub use holding::HoldingAccess;
pub(crate) use holding::Installation;
pub(crate) use holding::{DeliveryMode, HOLDING_TURNS};
pub(super) use holding::{ErasedHoldingRef, HoldingPosition, PositionAccess, PositionRef};
pub(crate) use leaf::LeafAuthorization;
use leaf::LeafSlot;
use record::Admission;
#[cfg(limen_target)]
pub(super) use record::RecordStorage;
pub use record::{DirectSlot, Pend, PendId, RecordSlot};
pub(super) use reference::HoldingIdentity;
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
