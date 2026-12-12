//! Logical Unit identity and lifecycle, with native resident material at its owner.

mod admission;
pub use admission::FirstAdmission;
pub(crate) use admission::Submission;
mod authority;
mod binding;
mod continuation;
pub mod founding;
mod identity;
mod inspection;
mod lifecycle;
mod locator;
mod pool;
mod record;
mod supervision;

pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{PermitError, PublishedUnit, UnitPermit, UnitRights};
pub use binding::KernelBinding;
pub(crate) use binding::{Affinity, ExecutionMemory};
pub(crate) use continuation::{CallResult, RETURN_WORDS};
pub(crate) use continuation::{
    FundedWaitOutcome, FundedWaitReply, UnitReservation, Units, WaitDestination,
};
pub use continuation::{KernelPool, Stacks, UnitRecord, fault};
pub(crate) use identity::ExecutionBindingId;
pub(crate) use identity::Scope;
pub use identity::UnitId;
pub use inspection::{InspectionStorage, ObserverStorage};
pub(crate) use inspection::{Observation, ObservationLocator};
use lifecycle::State;
pub use lifecycle::{End, ExecutionCause, ExecutionFault, FaultReason, Lifecycle};
pub(crate) use locator::UnitLocator;
pub(crate) use pool::Records;
#[cfg(test)]
pub(crate) use pool::room_units;
pub use pool::{Pool, UnitCustody};
pub use record::Record;
pub use supervision::{MemberPage, MemberStorage, Origin};

/// The placement policy supplied for this Unit pool.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum KernelProfile {
    Direct,
    /// Retain the original Context and its actual source throughout execution.
    Context,
}

use crate::utils::sync::treaty::TurnAcquireError;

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
    CallState,
    Inspected,
    Custody,
    Inspection(crate::basis::pend::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
