//! Install a grant or the complete founding group under the original Turn.

use crate::basis::pend::{BranchRevoker, Derivation, Founding, PendPool};
use crate::{
    basis::pend::{DeliveryMode, HoldingAccess, PreparedPosition},
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

use super::{CageLocator, CageOwner, Error, LocalHandle, LocalReceive, Received, Reservation};
use super::{InitialHandles, InitialReceive, State};

/// Admission policy of the original grant reservation. The result of
/// every admitted operation has the same single-handle shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GrantModes(u8);

impl GrantModes {
    pub const SHARE: Self = Self(1);
    pub const DERIVE: Self = Self(2);
    pub const TRANSFER: Self = Self(4);
    pub const ALL: Self = Self(Self::SHARE.0 | Self::DERIVE.0 | Self::TRANSFER.0);

    pub const fn from_bits(bits: u64) -> Option<Self> {
        if bits == 0 || bits > Self::ALL.0 as u64 {
            None
        } else {
            Some(Self(bits as u8))
        }
    }

    fn permits(self, operation: Self) -> bool {
        self.0 & operation.0 == operation.0
    }
}

impl State {
    // Only the delivery gate interprets this sidecar. A pending receipt
    // with the exact generation must be verified before using it.
    fn admission(&mut self, receive: LocalReceive) -> &mut GrantModes {
        &mut self.admission[receive.slot]
    }

    fn reserve_grant(
        &mut self,
        cage: super::CageId,
        audience: super::Audience,
        modes: GrantModes,
    ) -> Result<LocalReceive, Error> {
        let receive = self.reserve(cage, audience, super::Shape::Grant)?;
        *self.admission(receive) = modes;
        Ok(receive)
    }
}

impl CageLocator {
    pub(crate) fn grant_destination(
        self,
        held: &mut TurnAccess<'_>,
        receive: LocalReceive,
    ) -> Result<Delivery, Error> {
        if receive.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        let Reservation::Grant(handle) = self.locked(held)?.delivery_destination(receive)? else {
            return Err(Error::TypeMismatch);
        };
        Ok(Delivery {
            reference: self,
            receive,
            handle,
        })
    }

    pub(crate) fn reserve_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: super::BindingRef,
        modes: GrantModes,
    ) -> Result<LocalReceive, Error> {
        self.source_state(held, Some(binding))?.reserve_grant(
            self.id(),
            super::Audience::Binding(binding.local()),
            modes,
        )
    }
}

impl CageOwner {
    pub fn reserve(&self) -> Result<LocalReceive, Error> {
        self.reserve_grant(GrantModes::ALL)
    }

    pub fn reserve_grant(&self, modes: GrantModes) -> Result<LocalReceive, Error> {
        let reference = self.0;
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.reserve_grant(reference.id(), super::Audience::Owner, modes)
        })?
    }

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
        self.0.initial_delivery(receive, index)
    }
}

impl CageLocator {
    pub(crate) fn reserve_pair(
        self,
        held: &mut TurnAccess<'_>,
        binding: super::BindingRef,
    ) -> Result<InitialReceive, Error> {
        let receipt = self.source_state(held, Some(binding))?.reserve(
            self.id(),
            super::Audience::Binding(binding.local()),
            super::Shape::Initial(2),
        )?;
        Ok(InitialReceive { receipt, count: 2 })
    }
    /// Construct only the two opaque positions. The founding Turn still
    /// checks the original group, audience and both reserved handles.
    pub(crate) fn pair_positions(
        self,
        receive: InitialReceive,
    ) -> Result<[InitialDelivery; 2], Error> {
        if receive.receipt.cage != self.id() || receive.count != 2 {
            return Err(Error::TypeMismatch);
        }
        Ok([0, 1].map(|index| InitialDelivery {
            reference: self,
            receive,
            index,
        }))
    }
    pub(crate) fn pending_pair(
        self,
        held: &mut TurnAccess<'_>,
        receive: InitialReceive,
    ) -> Result<[LocalHandle; 2], Error> {
        if receive.receipt.cage != self.id() {
            return Err(Error::StaleReceive);
        }
        let group = InitialDelivery {
            reference: self,
            receive,
            index: 0,
        }
        .group(self.locked(held)?)?;
        group.as_slice().try_into().map_err(|_| Error::TypeMismatch)
    }
    pub(crate) fn initial_delivery(
        &self,
        receive: InitialReceive,
        index: usize,
    ) -> Result<InitialDelivery, Error> {
        let reference = *self;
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

/// The actual receiving owner alone can appoint its completion.
pub(in crate::basis) struct ReceiveSeal(());

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Delivery {
    reference: CageLocator,
    receive: LocalReceive,
    handle: LocalHandle,
}

impl Delivery {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
    }

    fn check(
        &self,
        held: &mut TurnAccess<'_>,
        operation: GrantModes,
    ) -> Result<PreparedPosition, Error> {
        let state = self.reference.locked(held)?;
        let Reservation::Grant(handle) = state.delivery_destination(self.receive)? else {
            return Err(Error::TypeMismatch);
        };
        if handle != self.handle {
            return Err(Error::StaleReceive);
        }
        if !state.admission(self.receive).permits(operation) {
            return Err(Error::TypeMismatch);
        }
        if !state.handle(self.handle)?.is_reserved() {
            return Err(Error::StaleHandle);
        }
        Ok(self.reference.prepared(self.handle, held)?)
    }

    pub(crate) fn deliver<Permit: Copy + Send + Sync>(
        self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
        mode: DeliveryMode,
    ) -> Result<LocalHandle, Error> {
        let operation = match mode {
            DeliveryMode::Share => GrantModes::SHARE,
            DeliveryMode::Transfer => GrantModes::TRANSFER,
        };
        let destination = self.check(held, operation)?;
        Ok(
            source.deliver_receive(held, destination, mode, ReceiveSeal(()), |held, _| {
                self.publish(held)
            })?,
        )
    }

    pub(in crate::basis) fn derive<'turn, Permit, F>(
        self,
        proof: Derivation<'_, 'turn, Permit, F>,
        pool: &'static PendPool<Permit>,
    ) -> Result<(LocalHandle, BranchRevoker), Error>
    where
        Permit: Copy + Send + Sync + 'static,
        F: FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>),
    {
        proof.commit_receive(
            pool,
            |held| self.check(held, GrantModes::DERIVE),
            |held, _| self.publish(held),
            ReceiveSeal(()),
        )
    }

    fn publish(&self, held: &mut TurnAccess<'_>) -> LocalHandle {
        let state = self.reference.locked(held).expect("preflighted live cage");
        state
            .receive(self.receive)
            .expect("preflighted receive")
            .resolve(Ok(Received::Grant(self.handle)));
        self.handle
    }
}

/// A position in the exact group appointed for founding grants. The
/// constructor preflights every position and owns the joint commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct InitialDelivery {
    reference: CageLocator,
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

    pub(in crate::basis) fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.position(held).map(|_| ())
    }

    fn position(&self, held: &mut TurnAccess<'_>) -> Result<PreparedPosition, Error> {
        let state = self.reference.locked(held)?;
        let handle = self.group(state)?.as_slice()[self.index];
        Ok(self.reference.prepared(handle, held)?)
    }

    pub(in crate::basis) fn issue_root<Permit: Copy + Send + Sync>(
        &self,
        held: &mut TurnAccess<'_>,
        storage: &'static PendPool<Permit>,
        permit: Permit,
        founding: &mut Founding<Permit>,
    ) -> (HoldingAccess<Permit>, BranchRevoker) {
        let receiver = self.position(held).expect("preflighted initial receiver");
        founding.install_at(held, storage, receiver, permit, ReceiveSeal(()))
    }

    pub(in crate::basis) fn publish_receipt<Permit: Copy + Send + Sync + 'static>(
        &self,
        held: &mut TurnAccess<'_>,
        founding: &Founding<Permit>,
    ) {
        founding.check_complete();
        let state = self.reference.locked(held).expect("preflighted live cage");
        let group = self.group(state).expect("preflighted receive group");
        for handle in group.as_slice() {
            let position = state.handle(*handle).expect("installed initial handle");
            assert!(!position.is_vacant() && !position.is_reserved());
        }
        state
            .receive(self.receive.receipt)
            .expect("preflighted receive")
            .resolve(Ok(Received::Initial(group)));
    }
}
