//! Held authorization, supplied branch records and compact founding issues.

mod branch;
mod holding;
pub mod initial;
mod issue;
mod location;
#[cfg(limen_target)]
pub mod pair;
mod record;
mod reference;
pub mod role;
mod root;
mod supply;
pub(super) use location::PendLocator;
pub use root::RootIndex;
pub(super) use root::{DistributionGate, Root, RootRef};

#[cfg(test)]
pub(crate) use branch::MAX_DEPTH;
pub(crate) use branch::UseTarget;
pub use branch::{BranchRevoker, EdgeMaterial, Sweep};
pub(crate) use branch::{CHAIN_TURNS, Discovery, PreparedUse};
pub(super) use branch::{DeriveSeal, IssueSeal};
pub(crate) use branch::{
    PreparedShutObservation, ShutBranch, ShutObservation, ShutObservationLocator,
};
pub(crate) use branch::{RegisteredUse, Registration};
pub use branch::{ShutPermit, SweepProgress};
pub(crate) use holding::PreparedPosition;
pub(crate) use holding::{DeliveryMode, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS};
pub(super) use holding::{
    ErasedHoldingRef, HeldPend, HoldingOwner, HoldingPosition, PositionRef, PositionSeal,
    RootReceipt,
};
pub use holding::{HoldingAccess, HoldingSlot};
pub(super) use issue::{Derivation, Founding};
pub use location::{PendId, PendPool};
pub use record::Pend;
pub(super) use reference::HoldingIdentity;
pub(crate) use reference::WeakGrant;
pub use reference::{HoldingLocator, RecordObservation, StorageBorrow};
pub use supply::{PooledRecord, RecordCursor, RecordDiscovery, RetirementProgress, RootSupply};

use crate::utils::{allocator::treaty as allocator, sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Receiver,
    Installed,
    Revoked,
    DistributionClosed,
    Exhausted,
    IdentityExhausted,
    OrdinalExhausted,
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
