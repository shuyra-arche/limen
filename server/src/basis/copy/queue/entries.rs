//! Commit the exact FIFO/message entry and byte count under the Queue Turn.
use super::{Queue, QueueId, State};
use crate::basis::{
    copy::{
        Bytes, Error, INLINE_BYTES, MessageId, Payload, PayloadRef, Permit, Producer,
        ReservationId, Rights, message::Message,
    },
    pend::HoldingAccess,
};
use crate::utils::{
    identity::treaty::{InlineTable, Key, ReserveError, Slot},
    index::list::Neighbours,
    sync::treaty::{TurnAccess, TurnMode},
};

/// The queue retains the exact table position through all three message
/// phases. The FIFO may unlink an interior reservation without moving data.
pub(super) struct Entry {
    links: Neighbours<Slot>,
    message: Message,
}

fn links<const N: usize>(table: &mut InlineTable<Entry, N>, slot: Slot) -> &mut Neighbours<Slot> {
    let (key, _) = table
        .published_at(slot.index())
        .expect("retained FIFO member");
    &mut table.get_mut(key).expect("original position").links
}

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
            let message =
                state.check_reserved(reservation, Producer::trusted(producer), input.len())?;
            state.publish_reserved(message, Payload::Inline(bytes));
            Ok(message)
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
        let message = state.check_reserved(reservation, producer, bytes.as_slice().len())?;
        state.publish_reserved(message, Payload::Inline(bytes));
        Ok(message)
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
        let (key, bytes) = self.reservation(length)?.ok_or(Error::Capacity)?;
        self.append(key, Message::Reserved { producer, length });
        self.bytes = bytes;
        Ok(ReservationId::at(key.in_scope(id)))
    }

    fn cancel_reserved(&mut self, key: Key<QueueId>, producer: Producer) -> Result<(), Error> {
        if !matches!(*self.entry(key)?, Message::Reserved { producer: found, .. } if found == producer)
        {
            return Err(Error::Conflict);
        }
        self.remove(key);
        Ok(())
    }

    pub(in crate::basis::copy) fn reservation(
        &self,
        length: usize,
    ) -> Result<Option<(Key<()>, usize)>, Error> {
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
        Ok(self.candidate()?.map(|key| (key, bytes)))
    }

    fn candidate(&self) -> Result<Option<Key<()>>, Error> {
        match self.positions.next_key() {
            Ok(key) => Ok(Some(key)),
            Err(ReserveError::Capacity) => Ok(None),
            Err(ReserveError::IdentityExhausted) => Err(Error::IdentityExhausted),
            Err(ReserveError::OutputOccupied) => unreachable!("no output reservations"),
        }
    }

    fn append(&mut self, key: Key<()>, message: Message) {
        let links = self.order.append(&mut self.positions, key.slot(), links);
        self.positions.publish_next(key, Entry { links, message });
    }

    pub(in crate::basis::copy) fn front(&self, id: QueueId) -> Option<Key<QueueId>> {
        let at = self.order.first()?;
        let (key, _) = self
            .positions
            .published_at(at.index())
            .expect("retained head");
        Some(key.in_scope(id))
    }

    pub(super) fn at(&self, id: QueueId, index: usize) -> Option<(Key<QueueId>, &Message)> {
        let (key, entry) = self.positions.published_at(index)?;
        Some((key.in_scope(id), &entry.message))
    }

    /// Queue::check authenticated the enclosing QueueId in this Turn.
    pub(in crate::basis::copy) fn entry(&self, key: Key<QueueId>) -> Result<&Message, Error> {
        self.positions
            .get(key.local())
            .map(|entry| &entry.message)
            .ok_or(Error::Gone)
    }

    pub(super) fn entry_mut(&mut self, key: Key<QueueId>) -> &mut Message {
        &mut self
            .positions
            .get_mut(key.local())
            .expect("original message")
            .message
    }

    /// Prepare the exact identity for inline or snapshot publication.
    /// The caller retains the same Queue Turn through the commit.
    pub(in crate::basis::copy) fn check_reserved(
        &self,
        reservation: ReservationId,
        producer: Producer,
        length: usize,
    ) -> Result<MessageId, Error> {
        match *self.entry(reservation.0)? {
            Message::Reserved {
                producer: found,
                length: bytes,
            } if found == producer && bytes == length => Ok(MessageId::at(reservation.0)),
            _ => Err(Error::Conflict),
        }
    }

    pub(in crate::basis::copy) fn publish_reserved(
        &mut self,
        message: MessageId,
        payload: Payload,
    ) {
        self.entry_mut(message.0).publish(payload);
    }

    pub(in crate::basis::copy) fn promote(&mut self, key: Key<QueueId>, snapshot: PayloadRef) {
        assert_eq!(self.front(key.scope()), Some(key));
        self.entry_mut(key).promote(snapshot);
    }

    pub(super) fn remove(&mut self, key: Key<QueueId>) {
        let bytes = self.entry(key).expect("original message").length();
        self.order.unlink(&mut self.positions, key.slot(), links);
        self.positions
            .remove_settled(key.local())
            .expect("unlinked message");
        self.bytes -= bytes;
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/copy/index.rs"]
mod tests;
