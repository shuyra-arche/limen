//! Logical Unit identity and lifecycle, with native resident material at its owner.

mod authority;
mod binding;
mod continuation;
pub mod founding;
mod identity;
mod inspection;
mod lifecycle;
mod locator;
mod record;
mod supervision;

pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{PermitError, PublishedUnit, UnitPermit, UnitRights};
pub(crate) use binding::ExecutionMemory;
pub use binding::KernelBinding;
pub(crate) use continuation::{FundedWaitOutcome, FundedWaitReply, UnitReservation, Units};
pub use continuation::{KernelPool, Stacks, UnitRecord, fault};
pub(crate) use identity::Scope;
pub use identity::UnitId;
pub use inspection::{InspectionStorage, ObserverStorage};
pub(crate) use inspection::{Observation, ObservationLocator};
use lifecycle::State;
pub use lifecycle::{End, ExecutionCause, ExecutionFault, FaultReason, Lifecycle};
pub(crate) use locator::UnitLocator;
pub(crate) use record::Records;
#[cfg(test)]
pub(crate) use record::room_units;
pub use record::{Pool, Record, UnitCustody};
pub use supervision::{MemberPage, MemberStorage, Origin};

/// The placement policy supplied for this Unit pool.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum KernelProfile {
    Direct,
    /// Retain the original Context and its actual source throughout execution.
    Context,
}

use crate::metal::sync::treaty::TurnAcquireError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Capacity,
    IdentityExhausted,
    Gone,
    NotLive,
    NotEnding,
    NotEnded,
    MembersRemaining,
    PageSize,
    WaitResult,
    Inspected,
    Custody,
    Inspection(crate::basis::pend::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
