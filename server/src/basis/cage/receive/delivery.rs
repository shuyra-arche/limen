//! Install a grant or the complete founding group under the original Turn.

use crate::basis::pend::{self, BranchRevoker, RecordSlot, RecordStorage};
use crate::{
    basis::pend::{DeliveryMode, HoldingAccess, PreparedPosition},
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::{
    CageOwner, CageRef, Error, LocalHandle, LocalReceive, ReceiveState, Received, Reservation,
};
use super::{InitialHandles, InitialReceive, State};

impl CageOwner {
    pub(crate) fn delivery(&self, receive: LocalReceive) -> Result<Delivery, Error> {
        let reference = self.0;
        if receive.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            let Reservation::Grant(handle) = state.delivery_destination(receive)? else {
                return Err(Error::TypeMismatch);
            };
            Ok(Delivery {
                reference,
                receive,
                handle,
            })
        })?
    }

    pub(crate) fn initial_delivery(
        &self,
        receive: InitialReceive,
        index: usize,
    ) -> Result<InitialDelivery, Error> {
        let reference = self.0;
        if receive.receipt.cage != reference.id() {
            return Err(Error::StaleReceive);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            let destination = InitialDelivery {
                reference,
                receive,
                index,
            };
            destination.group(state)?;
            if index >= receive.count {
                return Err(Error::TypeMismatch);
            }
            Ok(destination)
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

    pub(in crate::basis) fn check(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        let state = self.reference.locked(held)?;
        let Reservation::Grant(handle) = state.delivery_destination(self.receive)? else {
            return Err(Error::TypeMismatch);
        };
        if handle != self.handle {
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

    pub(crate) fn deliver<Permit: Copy + Send + Sync>(
        self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
        mode: DeliveryMode,
    ) -> Result<LocalHandle, Error> {
        let destination = self.check(held)?;
        source.deliver_to(held, destination, mode)?;
        Ok(self.publish(held))
    }

    pub(crate) fn derive<Permit: Copy + Send + Sync>(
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

    fn publish(&self, held: &mut TurnAccess<'_>) -> LocalHandle {
        let state = self.reference.locked(held).expect("preflighted live cage");
        *state.receive(self.receive).expect("preflighted receive") =
            ReceiveState::Delivered(Received::Grant(self.handle));
        self.handle
    }
}

/// A position in the exact group appointed for founding grants. The
/// constructor preflights every position and owns the joint commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct InitialDelivery {
    reference: CageRef,
    receive: InitialReceive,
    index: usize,
}

impl InitialDelivery {
    pub(in crate::basis) fn belongs_to(self, owner: &CageOwner) -> bool {
        self.reference == owner.reference()
    }

    pub(crate) fn receive(self) -> InitialReceive {
        self.receive
    }

    pub(crate) fn count(self) -> usize {
        self.receive.count
    }

    pub(crate) fn first(self) -> bool {
        self.index == 0
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
    }

    fn group(&self, state: &mut State) -> Result<InitialHandles, Error> {
        match state.delivery_destination(self.receive.receipt)? {
            Reservation::Initial(group) if group.count == self.receive.count => Ok(group),
            _ => Err(Error::TypeMismatch),
        }
    }

    pub(in crate::basis) fn check(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        let state = self.reference.locked(held)?;
        let handle = self.group(state)?.as_slice()[self.index];
        Ok(self
            .reference
            .position(handle.slot)
            .reserved(held, handle.generation)?)
    }

    pub(in crate::basis) fn issue_root<Permit: Copy + Send + Sync, Issuer: Send>(
        &self,
        held: &mut TurnAccess<'_>,
        storage: &'static RecordStorage<Permit, Issuer>,
        permit: Permit,
        origin: crate::basis::pend::RootRef,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = self.check(held)?;
        Ok(storage.issue_root(held, receiver, permit, Some(origin))?)
    }

    pub(in crate::basis) fn publish_receipt(&self, held: &mut TurnAccess<'_>) {
        let state = self.reference.locked(held).expect("preflighted live cage");
        let group = self.group(state).expect("preflighted receive group");
        *state
            .receive(self.receive.receipt)
            .expect("preflighted receive") = ReceiveState::Delivered(Received::Initial(group));
    }
}
