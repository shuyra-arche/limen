//! Exact message identity, immutable payload and production state.

use crate::utils::identity::treaty::Key;

use crate::basis::{
    copy::{Error, Producer, QueueId},
    pend::PendId,
    unit::UnitId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReservationId(pub(in crate::basis::copy) Key<QueueId>);

impl ReservationId {
    pub(crate) fn queue(self) -> QueueId {
        self.0.scope()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MessageId(pub(in crate::basis::copy) Key<QueueId>);
impl MessageId {
    pub(crate) fn queue(self) -> QueueId {
        self.0.scope()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Payload {
    Inline(Bytes),
    Snapshot(crate::basis::copy::PayloadRef),
}

impl Payload {
    pub(crate) fn length(self) -> usize {
        match self {
            Self::Inline(bytes) => bytes.as_slice().len(),
            Self::Snapshot(payload) => payload.length(),
        }
    }
}

/// Historical provenance only. For a trusted producer the original grant
/// identifies the source and MessageId identifies its exact reservation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProducerId {
    Unit(UnitId),
    Kernel(PendId),
}

#[derive(Clone, Copy)]
pub(crate) struct Publication {
    pub(crate) producer: ProducerId,
    pub(crate) payload: Payload,
}

#[derive(Clone, Copy)]
pub(in crate::basis::copy) enum Message {
    Reserved(Producer),
    Published(Publication),
    Claimed(Publication, Claim),
}

/// Physically prepaid storage for an inline payload or byte result.
pub const INLINE_BYTES: usize = 96;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bytes {
    storage: [u8; INLINE_BYTES],
    length: usize,
}

impl Bytes {
    pub(crate) fn from_slice(input: &[u8]) -> Result<Self, Error> {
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

use claim::Claim;
pub(in crate::basis::copy) mod claim;
pub(in crate::basis::copy) mod producer;
