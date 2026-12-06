//! Logical Unit identity and lifecycle, with native resident material at its owner.

mod authority;
mod execution;
pub mod first_issue;
mod identity;
mod inspection;
mod lifecycle;
mod record;
mod supervision;

pub use authority::{PermitError, PublishedUnit, UnitPermit, UnitRights};
pub(crate) use execution::{ExecutionMemory, UnitReservation, Units};
pub use execution::{KernelBinding, KernelPool, Stacks, UnitRecord, fault};
pub(crate) use identity::Scope;
pub use identity::UnitId;
pub use inspection::{InspectionStorage, ObserverStorage};
pub(crate) use inspection::{Observation, ObservationLocator};
use lifecycle::State;
pub use lifecycle::{End, ExecutionCause, ExecutionFault, FaultReason, Lifecycle};
pub(crate) use record::Records;
#[cfg(test)]
pub(crate) use record::room_units;
pub use record::{Pool, Record, UnitCustody};
pub use supervision::{MemberPage, MemberStorage, Origin};

use super::room::FundId;

/// The dispatch class appointed when publishing the original Unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Queue {
    Ordinary,
    Funded(FundId),
}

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
