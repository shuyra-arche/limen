//! Copy's exact destination and independently retained result.

#[cfg(limen_target)]
use crate::basis::{copy::PayloadRef, pend::Installation};
use crate::{
    basis::copy::{Bytes, INLINE_BYTES, QueueId},
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

#[cfg(limen_target)]
use super::LocalHandle;
use super::{
    Audience, CageOwner, CageReceipts, CageRef, Error, LocalReceive, Material, ReceiveState, Shape,
    State,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Bytes,
    #[cfg(limen_target)]
    Payload,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyReceive {
    receipt: LocalReceive,
    target: CopyTarget,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis::cage) struct CopyTarget {
    queue: QueueId,
    maximum: usize,
}

impl From<CopyReceive> for LocalReceive {
    fn from(receive: CopyReceive) -> Self {
        receive.receipt
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis::cage) struct CopyBytes {
    target: CopyTarget,
    bytes: Option<Bytes>,
}

impl CopyBytes {
    pub(super) fn same_receiver(self, other: Self) -> bool {
        self.target == other.target
    }
}

#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub(in crate::basis::cage) struct PayloadPositions {
    pub(super) target: CopyTarget,
    pub(super) handles: [LocalHandle; 2],
    pub(super) result: Option<PayloadRef>,
}

#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub struct PayloadResult {
    pub select: LocalHandle,
    pub read: LocalHandle,
    pub(crate) original: PayloadRef,
}

#[cfg(limen_target)]
impl PayloadResult {
    pub fn length(self) -> usize {
        self.original.length()
    }
}

impl CopyReceive {
    fn shape(self) -> Shape {
        match self.kind {
            Kind::Bytes => Shape::Bytes(CopyBytes {
                target: self.target,
                bytes: None,
            }),
            #[cfg(limen_target)]
            Kind::Payload => Shape::Payload(self.target),
        }
    }
}

impl CageOwner {
    /// Reserve literal byte storage for this exact queue.
    pub fn reserve_bytes(&self, queue: QueueId, maximum: usize) -> Result<CopyReceive, Error> {
        if maximum == 0 || maximum > INLINE_BYTES {
            return Err(Error::Capacity);
        }
        self.reserve_copy(CopyTarget { queue, maximum }, Kind::Bytes)
    }

    /// Reserve both capability slots for one Cell-backed delivery.
    #[cfg(limen_target)]
    pub fn reserve_payload(&self, queue: QueueId, maximum: usize) -> Result<CopyReceive, Error> {
        if maximum == 0 {
            return Err(Error::Capacity);
        }
        self.reserve_copy(CopyTarget { queue, maximum }, Kind::Payload)
    }

    fn reserve_copy(&self, target: CopyTarget, kind: Kind) -> Result<CopyReceive, Error> {
        let shape = match kind {
            Kind::Bytes => Shape::Bytes(CopyBytes {
                target,
                bytes: None,
            }),
            #[cfg(limen_target)]
            Kind::Payload => Shape::Payload(target),
        };
        Ok(CopyReceive {
            receipt: self.reserve_for(shape)?,
            target,
            kind,
        })
    }

    pub(crate) fn copy_delivery(&self, receive: CopyReceive) -> Result<CopyDelivery, Error> {
        if self.0.id() != receive.receipt.cage {
            return Err(Error::StaleReceive);
        }
        Ok(CopyDelivery {
            cage: self.0,
            receive,
        })
    }
}

impl CageReceipts {
    /// Snapshot the original retained bytes with no borrowed Cage storage.
    pub fn bytes_result(&self, receive: CopyReceive) -> Result<Option<Bytes>, Error> {
        if receive.kind != Kind::Bytes {
            return Err(Error::TypeMismatch);
        }
        match self.copy_result(receive)? {
            Some(Material::Bytes(result)) => Ok(result.bytes),
            None => Ok(None),
            Some(_) => unreachable!("checked Copy receive"),
        }
    }

    #[cfg(limen_target)]
    pub fn payload_result(&self, receive: CopyReceive) -> Result<Option<PayloadResult>, Error> {
        if receive.kind != Kind::Payload {
            return Err(Error::TypeMismatch);
        }
        match self.copy_result(receive)? {
            Some(Material::Payload(group)) => {
                let [select, read] = group.handles;
                Ok(Some(PayloadResult {
                    select,
                    read,
                    original: group.result.expect("delivered payload"),
                }))
            }
            None => Ok(None),
            Some(_) => unreachable!("checked Copy receive"),
        }
    }

    fn copy_result(&self, receive: CopyReceive) -> Result<Option<Material>, Error> {
        let reference = self.0;
        if reference.id() != receive.receipt.cage {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.result_for(receive.receipt, Audience::Owner, receive.shape())
        })?
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct CopyDelivery {
    cage: CageRef,
    receive: CopyReceive,
}

impl CopyDelivery {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.cage.plan(plan);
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
        if self.receive.target.queue != queue {
            return Err(Error::TypeMismatch);
        }
        if length > self.receive.target.maximum {
            return Err(Error::Capacity);
        }
        self.original(self.cage.locked(held)?)?;
        Ok(())
    }

    fn original(self, state: &mut State) -> Result<Material, Error> {
        let original = state.delivery_destination(self.receive.receipt)?;
        self.receive.shape().check(original)?;
        Ok(original)
    }

    pub(crate) fn publish_bytes(self, held: &mut TurnAccess<'_>, bytes: Bytes) {
        let state = self.cage.locked(held).expect("preflighted receiving Cage");
        let material = CopyBytes {
            target: self.receive.target,
            bytes: Some(bytes),
        };
        *state
            .receive(self.receive.receipt)
            .expect("original Bytes receipt") = ReceiveState::Delivered(Material::Bytes(material));
    }

    #[cfg(limen_target)]
    pub(in crate::basis) fn payload_positions(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<[Installation; 2], Error> {
        let state = self.cage.locked(held)?;
        let Material::Payload(group) = self.original(state)? else {
            return Err(Error::TypeMismatch);
        };
        let [a, b] = group.handles;
        Ok([
            self.cage.position(a.slot).reserved(held, a.generation)?,
            self.cage.position(b.slot).reserved(held, b.generation)?,
        ])
    }

    #[cfg(limen_target)]
    pub(in crate::basis) fn publish_payload(self, held: &mut TurnAccess<'_>, payload: PayloadRef) {
        let state = self.cage.locked(held).expect("preflighted receiving Cage");
        let Material::Payload(mut original) = self.original(state).expect("preflighted receive")
        else {
            unreachable!("preflighted Payload positions");
        };
        original.result = Some(payload);
        *state
            .receive(self.receive.receipt)
            .expect("original Payload receipt") =
            ReceiveState::Delivered(Material::Payload(original));
    }
}
