//! Bounded message ownership and cooperative delivery between Cages.

mod message;
mod payload;
mod pull;
mod queue;

pub use super::Retirement as CloseProgress;
pub(crate) use message::producer::Producer;
pub use message::{Bytes, INLINE_BYTES, MessageId, ProducerId, ReservationId};
pub(crate) use message::{Payload, Publication};
pub(in crate::basis) use payload::PayloadRef;
pub use payload::PayloadSlot;
pub(super) use payload::PrivateSeal;
pub(crate) use pull::PreparedPull;
pub use pull::{PullKey, PullOutcome, PullSlot};
pub(crate) use queue::CloseStep;
pub(super) use queue::authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub use queue::authority::{Permit, PublishedQueue, Rights};
pub(crate) use queue::claim::{Claim, PullState};
pub use queue::observation::{CopyWaits, QueueObservation};
pub use queue::{Limits, Queue, QueueGrants, QueueId, QueueOwner};

use crate::{basis::pend, utils::sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cage(crate::basis::cage::Error),
    Cell(crate::basis::material::Error),
    Flat(crate::basis::flat::Error),
    Pend(pend::Error),
    Unit(crate::basis::unit::Error),
    Busy,
    Capacity,
    Conflict,
    IdentityExhausted,
    Gone,
    Scope,
    Rights,
    Shutting,
}

impl From<crate::basis::cage::Error> for Error {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<crate::basis::unit::Error> for Error {
    fn from(error: crate::basis::unit::Error) -> Self {
        Self::Unit(error)
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/copy/mod.rs"]
mod tests;
