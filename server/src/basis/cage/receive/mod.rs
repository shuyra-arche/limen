//! Receipt identities, audiences and protected delivery.

use super::{BindingRef, TurnAccess};
use super::{
    CageId, CageLocator, CageOwner, Error, Generation, LocalHandle, SUPPLIED_HANDLES, State, pend,
};
use crate::utils::identity::treaty::{Key, LocalPosition, Outcome, Use};

pub mod consent;
mod copy;
mod delivery;

use copy::CopyTarget;
use copy::PayloadPositions;
pub(in crate::basis) use copy::PayloadReceiveSeal;
pub use copy::PayloadResult;
pub use copy::{BytesResult, CopyDelivery, CopyReceive};

pub use delivery::GrantModes;
pub(in crate::basis) use delivery::ReceiveSeal;
pub(crate) use delivery::{Delivery, InitialDelivery};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalReceive {
    cage: CageId,
    pub(crate) slot: usize,
    pub(super) generation: Generation,
}

// The current trusted constructor supplies at most four founding grants.
pub(crate) const INITIAL_LIMIT: usize = 4;

impl LocalReceive {
    fn locator(self) -> CageLocator {
        self.cage.0
    }
}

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
    Grant {
        handle: LocalHandle,
        modes: GrantModes,
    },
    Initial(InitialHandles),
    Bytes(CopyTarget),
    Payload(PayloadPositions),
}

impl Reservation {
    fn shape(self) -> Shape {
        match self {
            Self::Grant { .. } => Shape::Grant(()),
            Self::Initial(group) => Shape::Initial(group.count),
            Self::Bytes(target) => Shape::Bytes(target),
            Self::Payload(group) => Shape::Payload(group.target),
        }
    }

    fn as_slice(&self) -> &[LocalHandle] {
        match self {
            Self::Grant { handle, .. } => core::slice::from_ref(handle),
            Self::Initial(group) => group.as_slice(),
            Self::Bytes(_) => &[],
            Self::Payload(group) => &group.handles,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Received {
    Grant(LocalHandle),
    Initial(InitialHandles),
    Bytes {
        maximum: usize,
        result: BytesResult,
    },
    Payload {
        maximum: usize,
        result: PayloadResult,
    },
}

impl Received {
    fn shape(self) -> Shape {
        match self {
            Self::Grant(_) => Shape::Grant(()),
            Self::Initial(group) => Shape::Initial(group.count),
            Self::Bytes { maximum, result } => {
                Shape::Bytes(CopyTarget::delivered(result.message, maximum))
            }
            Self::Payload { maximum, result } => {
                Shape::Payload(CopyTarget::delivered(result.message(), maximum))
            }
        }
    }
}

/// A Grant reservation fixes the permitted operation. Reading the
/// eventual single-handle result does not require that policy.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Shape<Admission = ()> {
    Grant(Admission),
    Initial(usize),
    Bytes(CopyTarget),
    Payload(CopyTarget),
}

/// A cancellation is itself a terminal result. The pending shape
/// describes only what can be received. The producer checks its operation.
pub(super) type ReceiveState = Outcome<Reservation, Result<Received, Cancelled>>;
#[derive(Clone, Copy)]
pub(super) struct Cancelled;

impl ReceiveState {
    /// Claim exactly the reservation that still needs its handles returned.
    /// Completed deliveries and terminal receipts survive a close sweep.
    fn cancel_reservation(&mut self) -> Option<Reservation> {
        let Self::Pending(reservation) = *self else {
            return None;
        };
        self.resolve(Err(Cancelled));
        Some(reservation)
    }

    fn destination(self) -> Result<Reservation, Error> {
        match self {
            Self::Pending(handle) => Ok(handle),
            Self::Ready(Err(Cancelled)) => Err(Error::Cancelled),
            Self::Ready(Ok(_)) => Err(Error::Delivered),
            Self::Vacant => Err(Error::StaleReceive),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Audience {
    Owner,
    Binding(Key<()>),
}

pub(super) type ReceivePosition = LocalPosition<ReceiveState, Audience>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancel {
    Cancelled,
    Delivered,
}

impl State {
    pub(super) fn receive_positions(&mut self) -> impl Iterator<Item = &mut ReceivePosition> {
        self.positions.resident.receives.iter_mut().chain(
            self.positions
                .supplied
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
        shape: Shape<GrantModes>,
    ) -> Result<LocalReceive, Error> {
        self.check_open()?;
        if let Shape::Initial(count) = shape
            && !(1..=INITIAL_LIMIT).contains(&count)
        {
            return Err(Error::Capacity);
        }
        // Make one abandoned obligation progress even when no separate
        // worker is running. The original receive table is the work index.
        self.retire_abandoned_receive();
        // An absent Segment can still supply fresh Receive identities.
        // A retained receipt is capacity until its exact obligation settles.
        let mut reusable = self.positions.supplied.is_none();
        let position = self
            .receive_positions()
            .enumerate()
            .find_map(|(slot, entry)| {
                if !matches!(entry.state, ReceiveState::Vacant) {
                    reusable = true;
                    return None;
                }
                entry.next_generation().map(|generation| (slot, generation))
            });
        let (slot, generation) = position.ok_or(if reusable {
            Error::Capacity
        } else {
            Error::IdentityExhausted
        })?;
        let reserved = match shape {
            Shape::Grant(modes) => Reservation::Grant {
                handle: self.select_handles(cage, 1)?.handles[0],
                modes,
            },
            Shape::Initial(count) => Reservation::Initial(self.select_handles(cage, count)?),
            Shape::Bytes(target) => Reservation::Bytes(target),
            Shape::Payload(target) => {
                let [select, read, ..] = self.select_handles(cage, 2)?.handles;
                Reservation::Payload(PayloadPositions {
                    target,
                    handles: [select, read],
                })
            }
        };
        for handle in reserved.as_slice() {
            self.handle_positions()
                .nth(handle.slot)
                .expect("preflighted handle position")
                .reserve(handle.generation);
        }
        let position = self
            .receive_positions()
            .nth(slot)
            .expect("preflighted receive");
        position.audience = audience;
        position.advance(generation, ReceiveState::Pending(reserved));
        Ok(LocalReceive {
            cage,
            slot,
            generation,
        })
    }

    /// Select the complete group without consuming any generation. On
    /// refusal distinguish occupied positions and the optional fresh Segment
    /// from positions whose last generation has already settled.
    fn select_handles(&mut self, cage: CageId, count: usize) -> Result<InitialHandles, Error> {
        let mut possible = if self.positions.supplied.is_none() {
            SUPPLIED_HANDLES
        } else {
            0
        };
        let mut handles = None;
        let mut available = 0;
        for (slot, entry) in self.handle_positions().enumerate() {
            match entry.next_generation() {
                Ok(generation) => {
                    let handle = LocalHandle {
                        cage,
                        slot,
                        generation,
                    };
                    handles.get_or_insert([handle; INITIAL_LIMIT])[available] = handle;
                    available += 1;
                    possible += 1;
                    if available == count {
                        return Ok(InitialHandles {
                            handles: handles.expect("complete handle group"),
                            count,
                        });
                    }
                }
                Err(pend::Error::Installed) => possible += 1,
                Err(pend::Error::IdentityExhausted) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(if possible < count {
            Error::IdentityExhausted
        } else {
            Error::Capacity
        })
    }

    pub(super) fn result(
        &mut self,
        receive: LocalReceive,
        audience: Audience,
    ) -> Result<Option<LocalHandle>, Error> {
        match self.result_for(receive, audience, Shape::Grant(()))? {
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
        match receipt.state.use_result() {
            Some(Use::Ready(Ok(result))) => {
                shape.check(result.shape())?;
                Ok(Some(*result))
            }
            Some(Use::Pending(reserved)) => {
                shape.check(reserved.shape())?;
                Ok(None)
            }
            Some(Use::Ready(Err(Cancelled))) => Err(Error::Cancelled),
            None => Err(Error::StaleReceive),
        }
    }

    /// Closing cancels the reservation but keeps an observable receipt.
    /// Only the original audience or proven binding retirement can forget it.
    pub(super) fn close_receive(&mut self, index: usize) {
        let receipt = self
            .receive_positions()
            .nth(index)
            .expect("resident receive");
        if let Some(reserved) = receipt.state.cancel_reservation() {
            self.release_reservations(reserved);
        }
    }

    fn release_reservations(&mut self, reserved: Reservation) {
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
        // receipt() already rejected vacant or stale positions.
        if matches!(receipt.state, ReceiveState::Ready(Ok(_))) {
            return Ok(Cancel::Delivered);
        }
        if let Some(reserved) = receipt.state.cancel_reservation() {
            self.release_reservations(reserved);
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
        if !receipt.state.forget(|_| None) {
            return Err(Error::Pending);
        }
        Ok(())
    }

    /// The internal Unit audience has one exact binding and no reissue or
    /// delegation path. Its returned binding generation remains retired
    /// after reuse. Owner-held receipts have no automatic expiry proof.
    pub(super) fn retire_abandoned_receive(&mut self) -> bool {
        let index = self
            .positions
            .resident
            .receives
            .iter()
            .chain(
                self.positions.supplied
                    .iter()
                    .flat_map(|segment| segment.get().0.receives.iter()),
            )
            .position(|receipt| {
                !matches!(receipt.state, ReceiveState::Vacant)
                    && matches!(receipt.audience, Audience::Binding(binding) if !self.has_local_binding(binding))
            });
        let Some(index) = index else {
            return false;
        };
        self.retire_abandoned_at(index);
        true
    }

    /// The original Binding was proven absent in this same Cage Turn.
    fn retire_abandoned_at(&mut self, index: usize) {
        let receipt = self
            .receive_positions()
            .nth(index)
            .expect("original receive");
        let original = core::mem::replace(&mut receipt.state, ReceiveState::Vacant);
        if let ReceiveState::Pending(reserved) = original {
            // The internal delivery effect commits entirely under this
            // same Turn. A prepared identity has no outstanding effect.
            self.release_reservations(reserved);
        }
    }

    fn delivery_destination(&mut self, receive: LocalReceive) -> Result<Reservation, Error> {
        self.check_open()?;
        let receipt = self.receipt(receive)?;
        let audience = receipt.audience;
        let handle = receipt.state.destination()?;
        if matches!(audience, Audience::Binding(binding) if !self.has_local_binding(binding)) {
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

impl CageLocator {
    /// Advance at most one receive obligation whose exact internal binding
    /// permanently returned, while the Cage is open or shutting.
    /// An already published holding remains installed.
    pub fn advance_receive_retirement(self) -> Result<bool, Error> {
        self.storage.state.acquire(|state| {
            self.check(state)?;
            Ok(state.retire_abandoned_receive())
        })?
    }

    /// Retire only the receipt named by the service index. Check the
    /// audience stored on the original Cage generation before releasing it.
    pub(crate) fn retire_bound_receive(
        self,
        held: &mut TurnAccess<'_>,
        receive: LocalReceive,
    ) -> Result<bool, Error> {
        if receive.cage != self.id() {
            return Err(Error::WrongAudience);
        }
        let state = self.locked(held)?;
        let Audience::Binding(binding) = state.receipt(receive)?.audience else {
            return Err(Error::WrongAudience);
        };
        if state.has_local_binding(binding) {
            return Ok(false);
        }
        state.retire_abandoned_at(receive.slot);
        Ok(true)
    }

    pub(crate) fn terminal_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: BindingRef,
        receive: LocalReceive,
    ) -> Result<Option<Cancel>, Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        let receipt = self.source_state(held, Some(binding))?.receipt(receive)?;
        if receipt.audience != Audience::Binding(binding.local()) {
            return Err(Error::WrongAudience);
        }
        match receipt.state.use_result() {
            Some(Use::Pending(_)) => Ok(None),
            Some(Use::Ready(Ok(_))) => Ok(Some(Cancel::Delivered)),
            Some(Use::Ready(Err(_))) => Ok(Some(Cancel::Cancelled)),
            None => Err(Error::StaleReceive),
        }
    }
    pub(crate) fn result_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: BindingRef,
        receive: LocalReceive,
    ) -> Result<Option<LocalHandle>, Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        self.source_state(held, Some(binding))?
            .result(receive, Audience::Binding(binding.local()))
    }

    pub(crate) fn cancel_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: BindingRef,
        receive: LocalReceive,
    ) -> Result<Cancel, Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        self.source_state(held, Some(binding))?
            .cancel(receive, Audience::Binding(binding.local()))
    }

    pub(crate) fn forget_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: BindingRef,
        receive: LocalReceive,
    ) -> Result<(), Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        self.source_state(held, Some(binding))?
            .forget(receive, Audience::Binding(binding.local()))
    }
}

impl CageOwner {
    /// Prepay every destination in an initial result before admitting a constructor.
    pub fn reserve_initial(&self, count: usize) -> Result<InitialReceive, Error> {
        let receipt = self.reserve_for(Shape::Initial(count))?;
        Ok(InitialReceive { receipt, count })
    }

    fn reserve_for(&self, shape: Shape<GrantModes>) -> Result<LocalReceive, Error> {
        let reference = self.0;
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.reserve(reference.id(), Audience::Owner, shape)
        })?
    }
}

/// Trusted observation and settlement of owner-audience receipts.
pub struct CageReceipts(pub(super) CageLocator);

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
