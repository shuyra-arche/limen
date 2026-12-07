//! Bounded message ownership and cooperative delivery between Cages.

mod observation;
mod payload;
mod publication;
pub use publication::PublishedQueue;
mod queue;
mod receive;

pub use observation::CopyWaits;
pub(in crate::basis) use payload::PayloadRef;
pub use payload::PayloadSlot;
pub(crate) use queue::{CloseStep, Message};
pub use queue::{CloseProgress, Limits, MessageId, Queue, QueueOwner, QueueStatus, ReservationId};
pub(crate) use receive::{Claim, PullState};
pub use receive::{PullKey, PullOutcome, PullSlot, Receipt};

use crate::{
    basis::pend,
    metal::{identity::treaty::Generation, sync::treaty::TurnAcquireError},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueId {
    position: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights(u8);

impl Rights {
    pub const PUSH: Self = Self(1);
    pub const PULL: Self = Self(2);
    pub const PEEK: Self = Self(4);
    pub const DELETE: Self = Self(8);
    pub const ALL: Self = Self(15);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    const fn contains(self, right: Self) -> bool {
        self.0 & right.0 == right.0
    }
}

#[derive(Clone, Copy)]
pub struct Permit {
    queue: QueueId,
    rights: Rights,
}

impl Permit {
    pub(crate) fn check(self, queue: QueueId, right: Rights) -> Result<(), Error> {
        if self.queue != queue || !self.rights.contains(right) {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquisition(TurnAcquireError),
    Cage(crate::basis::cage::Error),
    Cell(crate::basis::cell::Error),
    Flat(crate::basis::flat::Error),
    Pend(pend::Error),
    Busy,
    Capacity,
    Conflict,
    Exhausted,
    Gone,
    Scope,
    Shutting,
}

impl From<crate::basis::cage::Error> for Error {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquisition(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

/// Physically prepaid storage for an inline payload or byte result.
pub const INLINE_BYTES: usize = 96;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bytes {
    storage: [u8; INLINE_BYTES],
    length: usize,
}

impl Bytes {
    fn from_slice(input: &[u8]) -> Result<Self, Error> {
        if input.len() > INLINE_BYTES {
            return Err(Error::Capacity);
        }
        let mut storage = [0; INLINE_BYTES];
        storage[..input.len()].copy_from_slice(input);
        Ok(Self {
            storage,
            length: input.len(),
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.storage[..self.length]
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/copy/mod.rs"]
mod tests;
