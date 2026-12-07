//! Bounded message ownership and cooperative delivery between Cages.

mod authority;
mod claim;
mod history;
mod message;
mod observation;
mod payload;
mod producer;
mod queue;

pub(super) use authority::{DeriveSeal, FoundingSeal, IssueSeal};
pub use authority::{Permit, PublishedQueue, Rights};
pub(crate) use claim::{Claim, PullState};
pub use history::{PullKey, PullOutcome, PullSlot, Receipt};
pub(crate) use message::Payload;
pub use message::{Bytes, INLINE_BYTES, MessageId, ReservationId};
pub use observation::{CopyWaits, QueueObservation};
pub(in crate::basis) use payload::PayloadRef;
pub use payload::PayloadSlot;
pub(super) use payload::PrivateSeal;
pub(crate) use producer::Producer;
pub(crate) use queue::CloseStep;
pub use queue::{CloseProgress, Limits, Queue, QueueGrants, QueueId, QueueOwner};

use crate::{basis::pend, metal::sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cage(crate::basis::cage::Error),
    Cell(crate::basis::cell::Error),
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
