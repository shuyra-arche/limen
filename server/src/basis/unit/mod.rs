//! Logical Unit identity and lifecycle, with native resident material at its owner.

mod end;
mod identity;
mod lifecycle;

pub use end::{End, ExecutionCause, ExecutionFault, FaultReason};
pub use identity::{Origin, UnitId};
pub use lifecycle::Lifecycle;

pub(crate) use identity::Scope;
#[cfg(any(limen_target, test))]
use lifecycle::State;

#[cfg(limen_target)]
mod binding;
#[cfg(limen_target)]
mod execution;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub mod fault;
#[cfg(limen_target)]
pub mod first_issue;
#[cfg(any(limen_target, test))]
mod inspection;
#[cfg(any(limen_target, test))]
mod members;
#[cfg(any(limen_target, test))]
mod observation;
#[cfg(any(limen_target, test))]
mod permit;
#[cfg(any(limen_target, test))]
mod record;
#[cfg(limen_target)]
mod stack;

#[cfg(limen_target)]
pub(crate) use binding::ExecutionMemory;
#[cfg(limen_target)]
pub use binding::KernelBinding;
#[cfg(limen_target)]
pub use execution::{KernelPool, UnitRecord};
#[cfg(limen_target)]
pub(crate) use execution::{UnitReservation, Units};
#[cfg(any(limen_target, test))]
pub use inspection::InspectionStorage;
#[cfg(any(limen_target, test))]
pub use members::{MemberPage, MemberStorage};
#[cfg(any(limen_target, test))]
pub(crate) use observation::Observation;
#[cfg(any(limen_target, test))]
pub use observation::ObserverStorage;
#[cfg(any(limen_target, test))]
pub use permit::{PermitError, UnitPermit, UnitRights};
#[cfg(any(limen_target, test))]
pub(crate) use record::Records;
#[cfg(test)]
pub(crate) use record::room_units;
#[cfg(any(limen_target, test))]
pub use record::{Pool, Record};
#[cfg(limen_target)]
pub use stack::Stacks;

#[cfg(any(limen_target, test))]
use super::room::FundId;

#[cfg(any(limen_target, test))]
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
    Inspection(crate::basis::pend::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
