//! Commit the exact FIFO/message entry and byte count under the Queue Turn.
use super::{Queue, QueueId, State};
use crate::basis::{
    copy::{
        Bytes, Claim, Error, INLINE_BYTES, MessageId, Payload, Permit, Producer, Publication,
        PullKey, ReservationId, Rights, message::Message,
    },
    pend::HoldingAccess,
};
use crate::utils::{
    identity::treaty::{Generation, Key, Slot},
    sync::treaty::{TurnAccess, TurnMode},
};

impl<const N: usize> Queue<N> {
    /// Reserve the original FIFO position and physical slot before copying.
    pub fn reserve(
        &self,
        id: QueueId,
        producer: HoldingAccess<Permit>,
        length: usize,
        mode: TurnMode,
    ) -> Result<ReservationId, Error> {
        self.with_right(id, producer, Rights::PUSH, mode, |state| {
            state.reserve(id, Producer::trusted(producer), length)
        })
    }

    /// Bound production is admitted only while the original Unit, holding
    /// and queue are protected. This path currently owns inline bytes only.
    pub(crate) fn reserve_bound(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        producer: Producer,
        length: usize,
    ) -> Result<ReservationId, Error> {
        assert!(producer.is_bound());
        if length == 0 || length > INLINE_BYTES {
            return Err(Error::Capacity);
        }
        producer.check(held, id)?;
        self.locked(held, id)?.reserve(id, producer, length)
    }

    /// Copy a bounded kernel slice outside the queue Turn, then publish the
    /// immutable result at the original reservation. A stale writer owns
    /// only its private temporary value and cannot touch a reused queue slot.
    pub fn publish(
        &self,
        reservation: ReservationId,
        producer: HoldingAccess<Permit>,
        input: &[u8],
        mode: TurnMode,
    ) -> Result<MessageId, Error> {
        let bytes = Bytes::from_slice(input)?;
        let key = reservation.0;
        self.with_right(key.scope(), producer, Rights::PUSH, mode, |state| {
            state.open()?;
            state.check_reserved(key, Producer::trusted(producer), input.len())?;
            state.publish_reserved(key, Payload::Inline(bytes));
            Ok(MessageId(key))
        })
    }

    /// Publish only the original bound inline reservation. Direct kernel
    /// publication cannot adopt a bound reservation using the same holding.
    pub(crate) fn publish_bound(
        &self,
        held: &mut TurnAccess<'_>,
        reservation: ReservationId,
        producer: Producer,
        bytes: Bytes,
    ) -> Result<MessageId, Error> {
        assert!(producer.is_bound());
        let key = reservation.0;
        producer.check(held, key.scope())?;
        let state = self.locked(held, key.scope())?;
        state.open()?;
        state.check_reserved(key, producer, bytes.as_slice().len())?;
        state.publish_reserved(key, Payload::Inline(bytes));
        Ok(MessageId(key))
    }

    /// The original producer can abandon a reservation even after revoke.
    pub fn cancel(
        &self,
        reservation: ReservationId,
        producer: HoldingAccess<Permit>,
    ) -> Result<(), Error> {
        let key = reservation.0;
        self.0.acquire(|state| {
            self.check(state, key.scope())?;
            state.cancel_reserved(key, Producer::trusted(producer))
        })?
    }

    /// Cancel the exact bound producer after the caller revalidates its
    /// original binding and holding. Branch revocation does not prevent
    /// returning an accepted reservation.
    pub(crate) fn cancel_bound(
        &self,
        held: &mut TurnAccess<'_>,
        reservation: ReservationId,
        producer: Producer,
    ) -> Result<(), Error> {
        assert!(producer.is_bound());
        producer.require_live(held)?;
        self.locked(held, reservation.queue())?
            .cancel_reserved(reservation.0, producer)
    }
}

impl<const N: usize> State<N> {
    fn reserve(
        &mut self,
        id: QueueId,
        producer: Producer,
        length: usize,
    ) -> Result<ReservationId, Error> {
        let (position, generation, bytes) = self.reservation(length)?.ok_or(Error::Capacity)?;
        self.positions
            .append(position, generation, length, Message::Reserved(producer));
        self.bytes = bytes;
        Ok(ReservationId(Key::new(id, position, generation)))
    }

    fn cancel_reserved(&mut self, key: Key<QueueId>, producer: Producer) -> Result<(), Error> {
        if !matches!(*self.entry(key)?, Message::Reserved(found) if found == producer) {
            return Err(Error::Conflict);
        }
        self.remove(key);
        Ok(())
    }

    pub(in crate::basis::copy) fn reservation(
        &self,
        length: usize,
    ) -> Result<Option<(Slot, Generation, usize)>, Error> {
        let limits = self.open()?;
        if length > limits.message_bytes {
            return Err(Error::Capacity);
        }
        let Some(bytes) = self
            .bytes
            .checked_add(length)
            .filter(|bytes| *bytes <= limits.queued_bytes)
        else {
            return Ok(None);
        };
        Ok(self
            .positions
            .candidate()?
            .map(|(slot, generation)| (slot, generation, bytes)))
    }

    pub(in crate::basis::copy) fn front(&self, id: QueueId) -> Option<Key<QueueId>> {
        self.positions.front(id)
    }

    pub(in crate::basis::copy) fn entry(&self, key: Key<QueueId>) -> Result<&Message, Error> {
        self.positions.get(key).map(|(_, entry)| entry)
    }

    pub(in crate::basis::copy) fn check_reserved(
        &self,
        key: Key<QueueId>,
        producer: Producer,
        length: usize,
    ) -> Result<(), Error> {
        let (bytes, entry) = self.positions.get(key)?;
        if bytes != length || !matches!(*entry, Message::Reserved(found) if found == producer) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(in crate::basis::copy) fn publish_reserved(&mut self, key: Key<QueueId>, message: Payload) {
        let (bytes, entry) = self.positions.get(key).expect("preflighted reservation");
        assert_eq!(bytes, message.length());
        let Message::Reserved(producer) = *entry else {
            unreachable!("preflighted reservation");
        };
        self.positions.replace(
            key,
            Message::Published(Publication {
                producer: producer.identity(),
                payload: message,
            }),
        );
    }

    pub(in crate::basis::copy) fn promote(&mut self, key: Key<QueueId>, message: Payload) {
        assert_eq!(self.front(key.scope()), Some(key));
        let (bytes, entry) = self.positions.get(key).expect("preflighted head");
        assert_eq!(bytes, message.length());
        let Message::Published(mut publication) = *entry else {
            unreachable!("preflighted published head");
        };
        assert!(matches!(publication.payload, Payload::Inline(_)));
        publication.payload = message;
        self.positions.replace(key, Message::Published(publication));
    }

    pub(in crate::basis::copy) fn claim(&mut self, key: Key<QueueId>, claim: Claim) {
        assert_eq!(self.front(key.scope()), Some(key));
        let Message::Published(message) = *self.entry(key).expect("preflighted head") else {
            unreachable!("preflighted published head");
        };
        self.positions
            .replace(key, Message::Claimed(message, claim));
    }

    pub(in crate::basis::copy) fn restore_claim(&mut self, key: Key<QueueId>, request: PullKey) {
        assert_eq!(self.front(key.scope()), Some(key));
        let Message::Claimed(message, claim) = *self.entry(key).expect("original claim") else {
            unreachable!("preflighted claim");
        };
        assert!(request == claim.request);
        self.positions.replace(key, Message::Published(message));
    }

    pub(in crate::basis::copy) fn deliver_claim(&mut self, key: Key<QueueId>, request: PullKey) {
        assert_eq!(self.front(key.scope()), Some(key));
        assert!(matches!(
            self.entry(key).expect("original claim"),
            Message::Claimed(_, claim) if request == claim.request
        ));
        self.remove(key);
    }

    pub(super) fn remove(&mut self, key: Key<QueueId>) {
        self.bytes -= self.positions.remove(key);
    }
}
