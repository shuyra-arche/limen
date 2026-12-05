//! Held authorization, supplied branch records and compact founding issues.

mod branch;
pub mod first_issue;
mod holding;
pub mod initial;
mod location;
mod record;
mod reference;
mod root;
mod supply;
pub(super) use location::PendLocator;
pub use root::RootIndex;
pub(super) use root::{DistributionGate, Root, RootRef};

#[cfg(test)]
pub(crate) use branch::MAX_DEPTH;
pub(crate) use branch::UseTarget;
pub(super) use branch::derive;
pub use branch::{BranchRevoker, EdgeMaterial, Sweep};
pub(crate) use branch::{CHAIN_TURNS, Discovery, PreparedUse};
pub(crate) use branch::{
    PreparedShutObservation, ShutBranch, ShutObservation, ShutObservationLocator,
};
pub(crate) use branch::{RegisteredUse, Registration};
pub use branch::{ShutPermit, SweepProgress};
pub(crate) use holding::PreparedPosition;
pub(crate) use holding::{DeliveryMode, HOLDING_PINS, HOLDING_TURNS};
pub(super) use holding::{ErasedHoldingRef, HeldPend, HoldingOwner, HoldingPosition, PositionRef};
pub use holding::{HoldingAccess, HoldingSlot};
pub use location::{PendId, PendPool};
pub(super) use record::RecordStorage;
pub use record::{DirectSlot, Pend, RecordSlot};
pub(super) use reference::HoldingIdentity;
pub(crate) use reference::WeakGrant;
pub use reference::{HoldingLocator, RecordObservation, StorageBorrow};
pub use supply::{
    DerivationSupply, PooledRecord, RecordCursor, RecordDiscovery, RetirementProgress, RootSupply,
};

use crate::metal::{memory::allocator::treaty as allocator, sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Receiver,
    Installed,
    Revoked,
    DistributionClosed,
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
