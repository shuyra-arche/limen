//! Copy's exact destination and independently retained result.

use crate::basis::{copy::PayloadRef, pend::PreparedPosition};
use crate::{
    basis::copy::{Bytes, INLINE_BYTES, MessageId, ProducerId, QueueId},
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

use super::{
    Audience, CageLocator, CageOwner, CageReceipts, Cancel, Error, LocalReceive, ReceiveState,
    Received, Reservation, Shape, State,
};
use super::{CageId, LocalHandle};
use crate::utils::identity::treaty::Key;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Bytes,
    Payload,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyReceive {
    receipt: LocalReceive,
    queue: QueueId,
    maximum: usize,
    kind: Kind,
}

impl From<CopyReceive> for LocalReceive {
    fn from(receive: CopyReceive) -> Self {
        receive.receipt
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BytesResult {
    pub message: MessageId,
    pub producer: ProducerId,
    pub bytes: Bytes,
}

impl BytesResult {
    pub fn as_slice(&self) -> &[u8] {
        self.bytes.as_slice()
    }
}

pub type PayloadResult = Payload<LocalHandle>;

#[derive(Clone, Copy)]
pub struct Payload<H> {
    pub producer: ProducerId,
    pub select: H,
    pub read: H,
    pub(crate) original: PayloadRef,
}

impl Payload<Key<()>> {
    fn in_scope(self, cage: CageId) -> PayloadResult {
        PayloadResult {
            producer: self.producer,
            select: LocalHandle::at(cage, self.select),
            read: LocalHandle::at(cage, self.read),
            original: self.original,
        }
    }
}

impl<H> Payload<H> {
    pub fn message(self) -> MessageId {
        self.original.message()
    }

    pub fn length(self) -> usize {
        self.original.length()
    }
}

impl CopyReceive {
    // The only issuer fixes the terms at the same time as the unique
    // receipt. A LocalReceive alone cannot make or change a CopyReceive.
    // Cancellation and close need only the reserved handles in the Cage.
    fn reserve(
        queue: QueueId,
        maximum: usize,
        kind: Kind,
        reserve: impl FnOnce(Shape<super::GrantModes>) -> Result<LocalReceive, Error>,
    ) -> Result<Self, Error> {
        if maximum == 0 || (kind == Kind::Bytes && maximum > INLINE_BYTES) {
            return Err(Error::Capacity);
        }
        Ok(Self {
            receipt: reserve(Shape::Copy(kind))?,
            queue,
            maximum,
            kind,
        })
    }

    fn result(self, state: &mut State, audience: Audience) -> Result<Option<Received>, Error> {
        let result = state.result_for(self.receipt, audience, Shape::Copy(self.kind))?;
        // Only the actual delivery survives. Compare it with the original
        // terms without consulting a possibly retired Queue or a new handle.
        let (message, length) = match result {
            Some(Received::Bytes(b)) => (b.message, b.as_slice().len()),
            Some(Received::Payload(p)) => (p.message(), p.length()),
            None => return Ok(None),
            Some(_) => unreachable!("checked Copy receive"),
        };
        if message.queue() != self.queue || length > self.maximum {
            return Err(Error::TypeMismatch);
        }
        Ok(result)
    }
}

impl CageLocator {
    pub(crate) fn reserve_copy_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: super::BindingRef,
        queue: QueueId,
        maximum: usize,
        bytes: bool,
    ) -> Result<CopyDelivery, Error> {
        let kind = if bytes { Kind::Bytes } else { Kind::Payload };
        let receive = CopyReceive::reserve(queue, maximum, kind, |shape| {
            self.source_state(held, Some(binding))?.reserve(
                self.id(),
                Audience::Binding(binding.local()),
                shape,
            )
        })?;
        Ok(CopyDelivery { receive })
    }
}

impl CageOwner {
    /// Reserve literal byte storage for this exact queue.
    pub fn reserve_bytes(&self, queue: QueueId, maximum: usize) -> Result<CopyReceive, Error> {
        CopyReceive::reserve(queue, maximum, Kind::Bytes, |shape| self.reserve_for(shape))
    }

    /// Reserve both capability slots for one Cell-backed delivery.
    pub fn reserve_payload(&self, queue: QueueId, maximum: usize) -> Result<CopyReceive, Error> {
        CopyReceive::reserve(queue, maximum, Kind::Payload, |shape| {
            self.reserve_for(shape)
        })
    }

    /// Delegate this exact destination without granting access to Cage receipts.
    pub fn copy_delivery(&self, receive: CopyReceive) -> Result<CopyDelivery, Error> {
        if self.0 != receive.receipt.locator() {
            return Err(Error::StaleReceive);
        }
        Ok(CopyDelivery { receive })
    }
}

impl CageReceipts {
    /// Snapshot the original retained bytes with no borrowed Cage storage.
    pub fn bytes_result(&self, receive: CopyReceive) -> Result<Option<BytesResult>, Error> {
        if receive.kind != Kind::Bytes {
            return Err(Error::TypeMismatch);
        }
        match self.copy_result(receive)? {
            Some(Received::Bytes(result)) => Ok(Some(result)),
            None => Ok(None),
            Some(_) => unreachable!("checked Copy receive"),
        }
    }

    pub fn payload_result(&self, receive: CopyReceive) -> Result<Option<PayloadResult>, Error> {
        if receive.kind != Kind::Payload {
            return Err(Error::TypeMismatch);
        }
        match self.copy_result(receive)? {
            Some(Received::Payload(result)) => Ok(Some(result.in_scope(self.0.id()))),
            None => Ok(None),
            Some(_) => unreachable!("checked Copy receive"),
        }
    }

    fn copy_result(&self, receive: CopyReceive) -> Result<Option<Received>, Error> {
        let reference = self.0;
        if reference != receive.receipt.locator() {
            return Err(Error::StaleReceive);
        }
        reference.position.storage.state.acquire(|state| {
            reference.check(state)?;
            receive.result(state, Audience::Owner)
        })?
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CopyDelivery {
    receive: CopyReceive,
}

impl CopyDelivery {
    fn cage(&self) -> CageLocator {
        self.receive.receipt.locator()
    }

    pub(crate) fn identity(self) -> LocalReceive {
        self.receive.receipt
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.cage().plan(plan);
    }

    pub(crate) fn wants_bytes(self) -> bool {
        self.receive.kind == Kind::Bytes
    }

    pub(crate) fn check(
        self,
        held: &mut TurnAccess<'_>,
        queue: QueueId,
        length: usize,
    ) -> Result<(), Error> {
        if self.receive.queue != queue {
            return Err(Error::TypeMismatch);
        }
        if length > self.receive.maximum {
            return Err(Error::Capacity);
        }
        self.original(self.cage().locked(held)?)?;
        Ok(())
    }

    fn original(self, state: &mut State) -> Result<Reservation, Error> {
        let original = state.delivery_destination(self.receive.receipt)?;
        Shape::Copy(self.receive.kind).check(original.shape())?;
        Ok(original)
    }

    /// Cancel the original reservation or establish that its exact identity
    /// has already retired. Never alter a new receive in a recycled slot.
    pub(crate) fn cancel_original(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = match self.cage().locked(held) {
            Ok(state) => state,
            Err(Error::Gone) => return Ok(()),
            Err(error) => return Err(error),
        };
        let receipt = match state.receipt(self.receive.receipt) {
            Ok(receipt) => receipt,
            Err(Error::StaleReceive) => return Ok(()),
            Err(error) => return Err(error),
        };
        if receipt.audience != Audience::Owner {
            return Err(Error::WrongAudience);
        }
        match receipt.state {
            ReceiveState::Pending(original) => {
                Shape::Copy(self.receive.kind).check(original.shape())?
            }
            ReceiveState::Ready(Err(_)) => return Ok(()),
            ReceiveState::Ready(Ok(_)) => return Err(Error::Delivered),
            ReceiveState::Closing(never) => match never {},
            ReceiveState::Vacant => unreachable!("checked original receipt"),
        }
        match state.cancel(self.receive.receipt, Audience::Owner)? {
            Cancel::Cancelled => Ok(()),
            Cancel::Delivered => Err(Error::Delivered),
        }
    }

    pub(crate) fn publish_bytes(
        self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        producer: ProducerId,
        bytes: Bytes,
    ) {
        let state = self
            .cage()
            .locked(held)
            .expect("preflighted receiving Cage");
        state
            .receive(self.receive.receipt)
            .expect("original Bytes receipt")
            .resolve(Ok(Received::Bytes(BytesResult {
                message,
                producer,
                bytes,
            })));
    }

    pub(crate) fn deliver_payload(
        self,
        held: &mut TurnAccess<'_>,
        producer: ProducerId,
        payload: PayloadRef,
    ) -> Result<(), crate::basis::copy::Error> {
        let positions = self.payload_positions(held)?;
        payload.deliver(held, positions, PayloadReceiveSeal(()))?;
        self.publish_payload(held, producer, payload);
        Ok(())
    }

    fn payload_positions(self, held: &mut TurnAccess<'_>) -> Result<[PreparedPosition; 2], Error> {
        let state = self.cage().locked(held)?;
        let Reservation::Payload(group) = self.original(state)? else {
            return Err(Error::TypeMismatch);
        };
        let [a, b] = group;
        Ok([
            self.cage().prepared(a, held)?,
            self.cage().prepared(b, held)?,
        ])
    }

    fn publish_payload(self, held: &mut TurnAccess<'_>, producer: ProducerId, payload: PayloadRef) {
        let state = self
            .cage()
            .locked(held)
            .expect("preflighted receiving Cage");
        let Reservation::Payload(original) = self.original(state).expect("preflighted receive")
        else {
            unreachable!("preflighted Payload positions");
        };
        let [select, read] = original;
        state
            .receive(self.receive.receipt)
            .expect("original Payload receipt")
            .resolve(Ok(Received::Payload(Payload {
                producer,
                select,
                read,
                original: payload,
            })));
    }
}

/// Only the complete Cage Payload receiver may install its pair of roots.
pub(in crate::basis) struct PayloadReceiveSeal(());

impl CopyDelivery {
    pub(crate) fn read_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: super::BindingRef,
    ) -> Result<(usize, Option<BytesResult>, Option<[LocalHandle; 2]>), Error> {
        match self.receive.result(
            self.cage().source_state(held, Some(binding))?,
            Audience::Binding(binding.local()),
        )? {
            Some(Received::Bytes(result)) => Ok((result.as_slice().len(), Some(result), None)),
            Some(Received::Payload(result)) => {
                let result = result.in_scope(self.cage().id());
                Ok((result.length(), None, Some([result.select, result.read])))
            }
            _ => Err(Error::Pending),
        }
    }
}
