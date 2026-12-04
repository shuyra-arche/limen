//! Receipt identities, audiences and protected delivery.

#[cfg(limen_target)]
use super::{CageBindingRef, TurnAccess};
use super::{CageId, CageOwner, CageRef, Error, Generation, LocalHandle, State};

mod copy;
mod delivery;

use crate::basis::copy::Bytes;
pub(crate) use copy::CopyDelivery;
pub use copy::CopyReceive;
use copy::CopyTarget;
#[cfg(limen_target)]
use copy::PayloadPositions;
#[cfg(limen_target)]
pub use copy::PayloadResult;

#[cfg(limen_target)]
pub(crate) use delivery::{Delivery, InitialDelivery};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalReceive {
    cage: CageId,
    slot: usize,
    pub(super) generation: Generation,
}

// The current trusted constructor supplies at most four founding grants.
pub(crate) const INITIAL_LIMIT: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitialReceive {
    receipt: LocalReceive,
    count: usize,
}

impl From<InitialReceive> for LocalReceive {
    fn from(receive: InitialReceive) -> Self {
        receive.receipt
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitialHandles {
    handles: [LocalHandle; INITIAL_LIMIT],
    count: usize,
}

impl InitialHandles {
    pub fn as_slice(&self) -> &[LocalHandle] {
        &self.handles[..self.count]
    }
}

#[derive(Clone, Copy)]
pub(super) enum Reservation {
    Grant(LocalHandle),
    Initial(InitialHandles),
    Bytes(CopyTarget),
    #[cfg(limen_target)]
    Payload(PayloadPositions),
}

impl Reservation {
    fn shape(self) -> Shape {
        match self {
            Self::Grant(_) => Shape::Grant,
            Self::Initial(group) => Shape::Initial(group.count),
            Self::Bytes(target) => Shape::Bytes(target),
            #[cfg(limen_target)]
            Self::Payload(group) => Shape::Payload(group.target),
        }
    }

    fn as_slice(&self) -> &[LocalHandle] {
        match self {
            Self::Grant(handle) => core::slice::from_ref(handle),
            Self::Initial(group) => group.as_slice(),
            Self::Bytes(_) => &[],
            #[cfg(limen_target)]
            Self::Payload(group) => &group.handles,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Received {
    Grant(LocalHandle),
    #[cfg(limen_target)]
    Initial(InitialHandles),
    Bytes {
        target: CopyTarget,
        bytes: Bytes,
    },
    #[cfg(limen_target)]
    Payload {
        target: CopyTarget,
        result: PayloadResult,
    },
}

impl Received {
    fn shape(self) -> Shape {
        match self {
            Self::Grant(_) => Shape::Grant,
            #[cfg(limen_target)]
            Self::Initial(group) => Shape::Initial(group.count),
            Self::Bytes { target, .. } => Shape::Bytes(target),
            #[cfg(limen_target)]
            Self::Payload { target, .. } => Shape::Payload(target),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Shape {
    Grant,
    Initial(usize),
    Bytes(CopyTarget),
    #[cfg(limen_target)]
    Payload(CopyTarget),
}

#[derive(Clone, Copy)]
pub(super) enum ReceiveState {
    Vacant,
    Reserved(Reservation),
    Delivered(Received),
    Cancelled,
}

impl ReceiveState {
    fn destination(self) -> Result<Reservation, Error> {
        match self {
            Self::Reserved(handle) => Ok(handle),
            Self::Cancelled => Err(Error::Cancelled),
            Self::Delivered(_) => Err(Error::Delivered),
            Self::Vacant => Err(Error::StaleReceive),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Audience {
    Owner,
    #[cfg(limen_target)]
    Binding(CageBindingRef),
}

pub(super) struct ReceivePosition {
    pub(super) generation: Option<Generation>,
    pub(super) audience: Audience,
    pub(super) state: ReceiveState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancel {
    Cancelled,
    Delivered,
}

impl State {
    pub(super) fn receive_positions(&mut self) -> impl Iterator<Item = &mut ReceivePosition> {
        self.resident.receives.iter_mut().chain(
            self.supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.receives.iter_mut()),
        )
    }

    pub(super) fn receive(&mut self, id: LocalReceive) -> Result<&mut ReceiveState, Error> {
        Ok(&mut self.receipt(id)?.state)
    }

    pub(super) fn receipt(&mut self, id: LocalReceive) -> Result<&mut ReceivePosition, Error> {
        let original = self
            .receive_positions()
            .nth(id.slot)
            .ok_or(Error::StaleReceive)?;
        if original.generation != Some(id.generation)
            || matches!(original.state, ReceiveState::Vacant)
        {
            return Err(Error::StaleReceive);
        }
        Ok(original)
    }
}

impl State {
    fn reserve(
        &mut self,
        cage: CageId,
        audience: Audience,
        shape: Shape,
    ) -> Result<LocalReceive, Error> {
        self.check_open()?;
        if let Shape::Initial(count) = shape
            && !(1..=INITIAL_LIMIT).contains(&count)
        {
            return Err(Error::Capacity);
        }
        // Make one abandoned obligation progress even when no separate
        // worker is running. The original receive table is the work index.
        #[cfg(limen_target)]
        self.retire_abandoned_receive();
        let (slot, generation) = self
            .receive_positions()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, ReceiveState::Vacant))
            .find_map(|(slot, entry)| {
                Generation::next(entry.generation).map(|generation| (slot, generation))
            })
            .ok_or(Error::Capacity)?;
        let reserved = {
            let mut positions = self
                .handle_positions()
                .enumerate()
                .filter_map(|(slot, entry)| {
                    let generation = entry.next_generation().ok()?;
                    Some(LocalHandle {
                        cage,
                        slot,
                        generation,
                    })
                });
            let mut next = || positions.next().ok_or(Error::Capacity);
            match shape {
                Shape::Grant => Reservation::Grant(next()?),
                Shape::Initial(count) => {
                    let mut handles = [next()?; INITIAL_LIMIT];
                    for handle in &mut handles[1..count] {
                        *handle = next()?;
                    }
                    Reservation::Initial(InitialHandles { handles, count })
                }
                Shape::Bytes(target) => Reservation::Bytes(target),
                #[cfg(limen_target)]
                Shape::Payload(target) => Reservation::Payload(PayloadPositions {
                    target,
                    handles: [next()?, next()?],
                }),
            }
        };
        for handle in reserved.as_slice() {
            self.handle_positions()
                .nth(handle.slot)
                .expect("preflighted handle position")
                .reserve(handle.generation);
        }
        *self
            .receive_positions()
            .nth(slot)
            .expect("preflighted receive") = ReceivePosition {
            generation: Some(generation),
            audience,
            state: ReceiveState::Reserved(reserved),
        };
        Ok(LocalReceive {
            cage,
            slot,
            generation,
        })
    }

    pub(super) fn result(
        &mut self,
        receive: LocalReceive,
        audience: Audience,
    ) -> Result<Option<LocalHandle>, Error> {
        match self.result_for(receive, audience, Shape::Grant)? {
            Some(Received::Grant(handle)) => Ok(Some(handle)),
            None => Ok(None),
            Some(_) => unreachable!("checked receive shape"),
        }
    }

    fn result_for(
        &mut self,
        receive: LocalReceive,
        audience: Audience,
        shape: Shape,
    ) -> Result<Option<Received>, Error> {
        let receipt = self.receipt(receive)?;
        if receipt.audience != audience {
            return Err(Error::WrongAudience);
        }
        match receipt.state {
            ReceiveState::Delivered(result) => {
                shape.check(result.shape())?;
                Ok(Some(result))
            }
            ReceiveState::Reserved(reserved) => {
                shape.check(reserved.shape())?;
                Ok(None)
            }
            ReceiveState::Cancelled => Err(Error::Cancelled),
            ReceiveState::Vacant => Err(Error::StaleReceive),
        }
    }

    pub(super) fn release_reservations(&mut self, reserved: Reservation) {
        for handle in reserved.as_slice() {
            self.handle(*handle)
                .expect("original reserved handle")
                .cancel_reservation();
        }
    }

    pub(super) fn cancel(
        &mut self,
        receive: LocalReceive,
        audience: Audience,
    ) -> Result<Cancel, Error> {
        let receipt = self.receipt(receive)?;
        if receipt.audience != audience {
            return Err(Error::WrongAudience);
        }
        match receipt.state {
            ReceiveState::Reserved(reserved) => {
                self.release_reservations(reserved);
                *self.receive(receive)? = ReceiveState::Cancelled;
            }
            ReceiveState::Delivered(_) => return Ok(Cancel::Delivered),
            ReceiveState::Cancelled => {}
            ReceiveState::Vacant => return Err(Error::StaleReceive),
        }
        Ok(Cancel::Cancelled)
    }

    pub(super) fn forget(
        &mut self,
        receive: LocalReceive,
        audience: Audience,
    ) -> Result<(), Error> {
        let receipt = self.receipt(receive)?;
        if receipt.audience != audience {
            return Err(Error::WrongAudience);
        }
        match receipt.state {
            ReceiveState::Vacant => return Err(Error::StaleReceive),
            ReceiveState::Reserved(_) => return Err(Error::Pending),
            ReceiveState::Delivered(_) | ReceiveState::Cancelled => {}
        }
        self.receipt(receive)?.state = ReceiveState::Vacant;
        Ok(())
    }

    /// The internal Unit audience has one exact binding and no reissue or
    /// delegation path. Its returned binding generation remains retired
    /// after reuse. Owner-held receipts have no automatic expiry proof.
    #[cfg(limen_target)]
    pub(super) fn retire_abandoned_receive(&mut self) -> bool {
        let retired = self
            .resident
            .receives
            .iter()
            .chain(
                self.supplied
                    .iter()
                    .flat_map(|segment| segment.get().0.receives.iter()),
            )
            .enumerate()
            .find(|(_, receipt)| {
                !matches!(receipt.state, ReceiveState::Vacant)
                    && matches!(receipt.audience, Audience::Binding(binding) if !self.has_binding(binding))
            })
            .map(|(index, receipt)| (index, receipt.state));
        let Some((index, original)) = retired else {
            return false;
        };
        if let ReceiveState::Reserved(reserved) = original {
            // The internal delivery effect commits entirely under this
            // same Turn. A prepared identity has no outstanding effect.
            self.release_reservations(reserved);
        }
        self.receive_positions()
            .nth(index)
            .expect("original receive")
            .state = ReceiveState::Vacant;
        true
    }

    fn delivery_destination(&mut self, receive: LocalReceive) -> Result<Reservation, Error> {
        self.check_open()?;
        let receipt = self.receipt(receive)?;
        #[cfg(limen_target)]
        let audience = receipt.audience;
        let handle = receipt.state.destination()?;
        #[cfg(limen_target)]
        if matches!(audience, Audience::Binding(binding) if !self.has_binding(binding)) {
            return Err(Error::StaleBinding);
        }
        Ok(handle)
    }
}

impl Shape {
    fn check(self, found: Self) -> Result<(), Error> {
        if self == found {
            Ok(())
        } else {
            Err(Error::TypeMismatch)
        }
    }
}

impl CageRef {
    /// Advance at most one receive obligation whose exact internal binding
    /// permanently returned, while the Cage is open or shutting.
    /// An already published holding remains installed.
    #[cfg(limen_target)]
    pub fn advance_receive_retirement(self) -> Result<bool, Error> {
        self.storage.state.acquire(|state| {
            self.check(state)?;
            Ok(state.retire_abandoned_receive())
        })?
    }

    #[cfg(limen_target)]
    pub(crate) fn reserve_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
    ) -> Result<LocalReceive, Error> {
        let state = self.source_state(held, Some(binding))?;
        state.reserve(self.id(), Audience::Binding(binding), Shape::Grant)
    }

    #[cfg(limen_target)]
    pub(crate) fn result_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
        receive: LocalReceive,
    ) -> Result<Option<LocalHandle>, Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        self.source_state(held, Some(binding))?
            .result(receive, Audience::Binding(binding))
    }

    #[cfg(limen_target)]
    pub(crate) fn cancel_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
        receive: LocalReceive,
    ) -> Result<Cancel, Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        self.source_state(held, Some(binding))?
            .cancel(receive, Audience::Binding(binding))
    }

    #[cfg(limen_target)]
    pub(crate) fn forget_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
        receive: LocalReceive,
    ) -> Result<(), Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        self.source_state(held, Some(binding))?
            .forget(receive, Audience::Binding(binding))
    }
}

impl CageOwner {
    /// Reserve a receipt with retained trusted-owner observation rights.
    pub fn reserve(&self) -> Result<LocalReceive, Error> {
        self.reserve_for(Shape::Grant)
    }

    /// Prepay every destination in an initial result before admitting a constructor.
    pub fn reserve_initial(&self, count: usize) -> Result<InitialReceive, Error> {
        let receipt = self.reserve_for(Shape::Initial(count))?;
        Ok(InitialReceive { receipt, count })
    }

    fn reserve_for(&self, shape: Shape) -> Result<LocalReceive, Error> {
        let reference = self.0;
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.reserve(reference.id(), Audience::Owner, shape)
        })?
    }
}

/// Trusted observation and settlement of owner-audience receipts.
pub struct CageReceipts(pub(super) CageRef);

impl CageReceipts {
    pub fn result(&self, receive: LocalReceive) -> Result<Option<LocalHandle>, Error> {
        let reference = self.0;
        if receive.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.result(receive, Audience::Owner)
        })?
    }

    /// Observe the original complete group without acquiring new holdings.
    pub fn initial_result(&self, receive: InitialReceive) -> Result<Option<InitialHandles>, Error> {
        let reference = self.0;
        if receive.receipt.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            match state.result_for(
                receive.receipt,
                Audience::Owner,
                Shape::Initial(receive.count),
            )? {
                #[cfg(limen_target)]
                Some(Received::Initial(result)) => Ok(Some(result)),
                None => Ok(None),
                Some(_) => unreachable!("checked receive shape"),
            }
        })?
    }

    pub fn cancel(&self, receive: impl Into<LocalReceive>) -> Result<Cancel, Error> {
        let receive = receive.into();
        let reference = self.0;
        if receive.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.cancel(receive, Audience::Owner)
        })?
    }

    pub fn forget(&self, receive: impl Into<LocalReceive>) -> Result<(), Error> {
        let receive = receive.into();
        let reference = self.0;
        if receive.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.forget(receive, Audience::Owner)
        })?
    }
}
