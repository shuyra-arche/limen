//! Receipt identities, audiences and protected delivery.

#[cfg(limen_target)]
use crate::basis::pend::{self, BranchRevoker, RecordSlot, RecordStorage};
use crate::basis::pend::{DeliveryMode, HoldingAccess, Installation};

#[cfg(limen_target)]
use super::CageBindingRef;
use super::{
    CageId, CageOwner, CageRef, Error, Generation, LocalHandle, State, TurnAccess, TurnPlan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalReceive {
    cage: CageId,
    slot: usize,
    pub(super) generation: Generation,
}

#[derive(Clone, Copy)]
pub(super) enum ReceiveState {
    Vacant,
    Reserved(LocalHandle),
    Delivered(LocalHandle),
    Cancelled,
}

impl ReceiveState {
    fn destination(self) -> Result<LocalHandle, Error> {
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
    pub(super) fn reserve(
        &mut self,
        cage: CageId,
        audience: Audience,
    ) -> Result<LocalReceive, Error> {
        self.check_open()?;
        // Make one abandoned obligation progress even when no separate
        // worker is running. The original receive table is the work index.
        #[cfg(limen_target)]
        self.retire_abandoned_receive()?;
        let (slot, generation) = self
            .receive_positions()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, ReceiveState::Vacant))
            .find_map(|(slot, entry)| {
                Generation::next(entry.generation).map(|generation| (slot, generation))
            })
            .ok_or(Error::Capacity)?;
        let (handle_slot, handle_position, handle_generation) = self
            .handle_positions()
            .enumerate()
            .find_map(|(slot, entry)| {
                let generation = entry.next_generation().ok()?;
                Some((slot, entry, generation))
            })
            .ok_or(Error::Capacity)?;
        let handle = LocalHandle {
            cage,
            slot: handle_slot,
            generation: handle_generation,
        };
        handle_position.reserve(handle_generation);
        *self
            .receive_positions()
            .nth(slot)
            .expect("preflighted receive") = ReceivePosition {
            generation: Some(generation),
            audience,
            state: ReceiveState::Reserved(handle),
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
        let receipt = self.receipt(receive)?;
        if receipt.audience != audience {
            return Err(Error::WrongAudience);
        }
        match receipt.state {
            ReceiveState::Delivered(handle) => Ok(Some(handle)),
            ReceiveState::Reserved(_) => Ok(None),
            ReceiveState::Cancelled => Err(Error::Cancelled),
            ReceiveState::Vacant => Err(Error::StaleReceive),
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
            ReceiveState::Reserved(handle) => {
                self.handle(handle)?.cancel_reservation();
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
    pub(super) fn retire_abandoned_receive(&mut self) -> Result<bool, Error> {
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
            return Ok(false);
        };
        if let ReceiveState::Reserved(handle) = original {
            // The internal delivery effect commits entirely under this
            // same Turn. A prepared identity has no outstanding effect.
            self.handle(handle)?.cancel_reservation();
        }
        self.receive_positions()
            .nth(index)
            .expect("original receive")
            .state = ReceiveState::Vacant;
        Ok(true)
    }

    fn delivery_destination(&mut self, receive: LocalReceive) -> Result<LocalHandle, Error> {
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

impl CageRef {
    /// Advance at most one receive obligation whose exact internal binding
    /// permanently returned, while the Cage is open or shutting.
    /// An already published holding remains installed.
    #[cfg(limen_target)]
    pub fn advance_receive_retirement(self) -> Result<bool, Error> {
        self.storage.state.acquire(|state| {
            self.check(state)?;
            state.retire_abandoned_receive()
        })?
    }

    #[cfg(limen_target)]
    pub(crate) fn reserve_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
    ) -> Result<LocalReceive, Error> {
        let state = self.source_state(held, Some(binding))?;
        state.reserve(self.id(), Audience::Binding(binding))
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
        let reference = self.0;
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.reserve(reference.id(), Audience::Owner)
        })?
    }

    pub(crate) fn delivery(&self, receive: LocalReceive) -> Result<Delivery, Error> {
        let reference = self.0;
        if receive.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            let handle = state.delivery_destination(receive)?;
            Ok(Delivery {
                reference,
                receive,
                handle,
            })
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

    pub fn cancel(&self, receive: LocalReceive) -> Result<Cancel, Error> {
        let reference = self.0;
        if receive.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.cancel(receive, Audience::Owner)
        })?
    }

    pub fn forget(&self, receive: LocalReceive) -> Result<(), Error> {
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

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Delivery {
    reference: CageRef,
    receive: LocalReceive,
    handle: LocalHandle,
}

impl Delivery {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
    }

    pub(in crate::basis) fn check(&self, held: &mut TurnAccess<'_>) -> Result<Installation, Error> {
        let state = self.reference.locked(held)?;
        if state.delivery_destination(self.receive)? != self.handle {
            return Err(Error::StaleReceive);
        }
        if !state.handle(self.handle)?.is_reserved() {
            return Err(Error::StaleHandle);
        }
        Ok(self
            .reference
            .position(self.handle.slot)
            .reserved(held, self.handle.generation)?)
    }

    pub(crate) fn deliver<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
        mode: DeliveryMode,
    ) -> Result<LocalHandle, Error> {
        let destination = self.check(held)?;
        source.deliver_to(held, destination, mode)?;
        Ok(self.publish(held))
    }

    #[cfg(limen_target)]
    pub(crate) fn derive<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
        storage: &'static RecordSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(LocalHandle, BranchRevoker), Error> {
        let destination = self.check(held)?;
        let (_, revoker) = pend::derive(source, held, storage, destination, narrowed)?;
        Ok((self.publish(held), revoker))
    }

    #[cfg(limen_target)]
    pub(in crate::basis) fn same_destination(&self, other: &Self) -> bool {
        self.handle == other.handle
    }

    /// Install a preflighted resident root in the original receiver and write
    /// that Cage's receipt in the same Turn as the enclosing group.
    #[cfg(limen_target)]
    pub(in crate::basis) fn issue_root<Permit: Copy + Send, Issuer: Send>(
        &self,
        held: &mut TurnAccess<'_>,
        storage: &'static RecordStorage<Permit, Issuer>,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = self.check(held)?;
        let issued = storage.issue_root(held, receiver, permit)?;
        self.publish(held);
        Ok(issued)
    }

    fn publish(&self, held: &mut TurnAccess<'_>) -> LocalHandle {
        let state = self.reference.locked(held).expect("preflighted live cage");
        *state.receive(self.receive).expect("preflighted receive") =
            ReceiveState::Delivered(self.handle);
        self.handle
    }
}
