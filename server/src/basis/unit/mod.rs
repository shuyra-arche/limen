//! Logical Unit identity and lifecycle, with native resident material at its owner.

mod end;
mod identity;
mod lifecycle;

pub use end::{End, ExecutionCause, ExecutionFault, FaultReason};
pub use identity::{Origin, UnitId};
pub use lifecycle::Lifecycle;

pub(crate) use identity::Scope;
use lifecycle::State;

mod binding;
mod execution;
pub mod fault;
pub mod first_issue;
mod inspection;
mod members;
mod observation;
mod permit;
mod publication;
pub use publication::PublishedUnit;
mod record;
mod stack;

pub(crate) use binding::ExecutionMemory;
pub use binding::KernelBinding;
pub use execution::{KernelPool, UnitRecord};
pub(crate) use execution::{UnitReservation, Units};
pub use inspection::InspectionStorage;
pub use members::{MemberPage, MemberStorage};
pub(crate) use observation::{Observation, ObservationLocator};
pub use observation::ObserverStorage;
pub use permit::{PermitError, UnitPermit, UnitRights};
pub(crate) use record::Records;
#[cfg(test)]
pub(crate) use record::room_units;
pub use record::{Pool, Record, UnitCustody};
pub use stack::Stacks;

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
