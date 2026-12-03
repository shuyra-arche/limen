//! Logical Unit identity and lifecycle, with native resident material at its owner.

mod end;
mod identity;
mod lifecycle;

pub use end::{End, ExecutionCause, ExecutionFault, FaultReason};
pub use identity::{Origin, UnitId};
pub use lifecycle::Lifecycle;

#[cfg(limen_target)]
pub(crate) use identity::Scope;
#[cfg(limen_target)]
use lifecycle::State;

#[cfg(limen_target)]
mod binding;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub mod fault;
#[cfg(limen_target)]
pub mod first_issue;
#[cfg(limen_target)]
mod inspection;
#[cfg(limen_target)]
mod members;
#[cfg(limen_target)]
mod observation;
#[cfg(limen_target)]
mod permit;
#[cfg(limen_target)]
mod record;
#[cfg(limen_target)]
mod stack;

#[cfg(limen_target)]
pub(crate) use binding::{ExecutionMemory, Queue};
#[cfg(limen_target)]
pub use binding::{KernelBinding, KernelProfile};
#[cfg(limen_target)]
pub use inspection::InspectionStorage;
#[cfg(limen_target)]
pub use members::{MemberPage, MemberStorage};
#[cfg(limen_target)]
pub use observation::ObserverStorage;
#[cfg(limen_target)]
pub use permit::{PermitError, UnitPermit, UnitRights};
#[cfg(limen_target)]
pub use record::{Pool, UnitRecord};
#[cfg(limen_target)]
pub(crate) use record::{UnitReservation, Units};
#[cfg(limen_target)]
pub use stack::Stacks;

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
