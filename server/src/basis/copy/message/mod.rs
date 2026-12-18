//! Exact message identity, immutable payload and production state.

use crate::utils::identity::treaty::Key;

use crate::basis::{
    copy::{Claim, Error, PayloadRef, Producer, QueueId},
    pend::PendId,
    unit::UnitId,
};

/// A reservation and its publication occupy one position and generation.
/// The type selects which operations may name it. The queue still checks
/// the actual producer and phase under its Turn.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct EntryId<const PUBLISHED: bool>(pub(in crate::basis::copy) Key<QueueId>);

pub type ReservationId = EntryId<false>;
pub type MessageId = EntryId<true>;

impl<const PUBLISHED: bool> EntryId<PUBLISHED> {
    pub(in crate::basis::copy) fn at(key: Key<QueueId>) -> Self {
        Self(key)
    }

    pub(crate) fn queue(self) -> QueueId {
        self.0.scope()
    }
}

impl<const PUBLISHED: bool> core::fmt::Debug for EntryId<PUBLISHED> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple(if PUBLISHED {
            "MessageId"
        } else {
            "ReservationId"
        })
        .field(&self.0)
        .finish()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Payload {
    Inline(Bytes),
    Snapshot(crate::basis::copy::PayloadRef),
}

impl Payload {
    pub(crate) fn length(&self) -> usize {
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
    Reserved { producer: Producer, length: usize },
    Published(Publication),
    Claimed(Publication, Claim),
}

impl Message {
    /// Publication transfers the original byte charge to the immutable
    /// payload. Claiming and restoring that publication keep it unchanged.
    pub(super) fn length(&self) -> usize {
        match self {
            Self::Reserved { length, .. } => *length,
            Self::Published(p) | Self::Claimed(p, _) => p.payload.length(),
        }
    }

    /// The queue has checked this producer and the prepaid length. Capture
    /// provenance from the reservation before releasing acting authority.
    pub(super) fn publish(&mut self, payload: Payload) {
        let Self::Reserved { producer, length } = self else {
            unreachable!("preflighted reservation");
        };
        assert_eq!(*length, payload.length());
        *self = Self::Published(Publication {
            producer: producer.identity(),
            payload,
        });
    }

    pub(super) fn promote(&mut self, snapshot: PayloadRef) {
        let Self::Published(publication) = self else {
            unreachable!("preflighted published head");
        };
        assert!(matches!(publication.payload, Payload::Inline(_)));
        assert_eq!(publication.payload.length(), snapshot.length());
        publication.payload = Payload::Snapshot(snapshot);
    }

    pub(super) fn claim(&mut self, claim: Claim) {
        let Self::Published(publication) = self else {
            unreachable!("preflighted published head");
        };
        *self = Self::Claimed(*publication, claim);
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

pub(in crate::basis::copy) mod producer;

impl Publication {
    pub(crate) fn deliver(
        self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        message: MessageId,
        destination: crate::basis::cage::CopyDelivery,
    ) -> Result<(), Error> {
        let Self { payload, producer } = self;
        if matches!(payload, Payload::Inline(_)) && !destination.wants_bytes() {
            return Err(Error::Conflict);
        }
        match payload {
            Payload::Inline(bytes) => destination.publish_bytes(held, message, producer, bytes),
            Payload::Snapshot(payload) if destination.wants_bytes() => {
                let bytes = payload.copy_bytes(held)?;
                payload.retire(held)?;
                destination.publish_bytes(held, message, producer, bytes);
            }
            Payload::Snapshot(payload) => {
                destination.deliver_payload(held, producer, payload)?;
            }
        }

        Ok(())
    }
}
