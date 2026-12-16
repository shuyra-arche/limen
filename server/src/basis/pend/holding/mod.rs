//! Linear installed holdings and their exact receive positions.
use super::{
    Error,
    branch::{AUTHORITY_TURNS, CHAIN_TURNS, PreparedUse, UseTarget},
    location::{PendId, PendLocator},
    reference::{HoldingLocator, PendRef, StorageBorrow},
};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

mod position;
pub use position::HoldingSlot;
pub(crate) use position::PreparedPosition;
pub(in crate::basis) use position::{HoldingOwner, HoldingPosition, PositionRef, PositionSeal};

/// The holding position and authority chain, without allocating edge material.
pub(crate) const HOLDING_AUTHORITY_TURNS: usize = 1 + AUTHORITY_TURNS;
/// The holding path and the edge supply needed for derivation or registration.
pub(crate) const HOLDING_TURNS: usize = 1 + CHAIN_TURNS;

/// One original stable Node pin per branch on the complete authority path.
pub(crate) const HOLDING_PINS: usize = super::branch::MAX_DEPTH;

/// Exactly one contribution to the original Pend's holding count. Moving it
/// between positions preserves that contribution. Only Pend may create it
/// or end its contribution under the original ledger's Turn.
pub(in crate::basis) struct HeldPend(pub(super) PendRef);

impl HeldPend {
    pub(in crate::basis) fn has_permit<Permit: 'static>(&self) -> bool {
        self.0.locator().has_permit::<Permit>()
    }
}

/// An exact position observation. A typed projection checks the original
/// storage's type and still needs the original position in the final Turn.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::basis) struct ErasedHoldingRef {
    position: PositionRef,
    generation: Generation,
    pend: PendLocator,
}

impl ErasedHoldingRef {
    fn new(position: PositionRef, generation: Generation, pend: PendLocator) -> Self {
        Self {
            position,
            generation,
            pend,
        }
    }

    pub(in crate::basis) fn typed<Permit: Copy>(self) -> Option<HoldingAccess<Permit>> {
        if !self.pend.has_permit::<Permit>() {
            return None;
        }
        Some(HoldingAccess(HoldingLocator {
            slot: self.position,
            generation: self.generation,
            pend: self.pend,
            permit: core::marker::PhantomData,
        }))
    }

    pub(in crate::basis) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.position.plan(plan);
        self.pend.plan(plan)
    }

    pub(in crate::basis) fn release(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if self.position.get(held, self.generation)? != self.pend {
            return Err(Error::Receiver);
        }
        self.pend.consume(held)?;
        let _settled = self.position.take(held, self.generation);
        Ok(())
    }
}

pub(crate) enum DeliveryMode {
    Share,
    Transfer,
}

/// Acting access to one exact installation. Copying this locator does not
/// add another contribution to the original ledger.
pub struct HoldingAccess<Permit: 'static>(pub(in crate::basis::pend) HoldingLocator<Permit>);

impl<Permit> Clone for HoldingAccess<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for HoldingAccess<Permit> {}

impl<Permit> PartialEq for HoldingAccess<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<Permit> Eq for HoldingAccess<Permit> {}

impl<Permit: Copy> HoldingAccess<Permit> {
    pub fn reference(self) -> HoldingLocator<Permit> {
        self.0
    }

    pub fn pend_id(self) -> PendId {
        self.0.pend_id()
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.plan(plan)
    }

    pub(crate) fn plan_authority(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.plan_authority(plan)
    }

    pub(crate) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.slot.plan(plan);
        self.0.pend.plan(plan)
    }

    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.0.resolve(held)
    }

    pub(crate) fn resolve_distribution(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.resolve_distribution_with_depth(held)
            .map(|(permit, _)| permit)
    }

    pub(in crate::basis::pend) fn resolve_distribution_with_depth(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(Permit, usize), Error> {
        self.0.check_holding(held)?;
        let (_, depth) = self.0.pend.check_ancestry(held, true)?;
        self.0.slot.check_distribution(held)?;
        Ok((self.0.pend.authority::<Permit>(held)?, depth))
    }

    pub(crate) fn deliver(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static HoldingSlot<Permit>,
        mode: DeliveryMode,
    ) -> Result<Self, Error> {
        let receiver = receiver.prepare(held)?;
        self.deliver_to(held, receiver, mode)
    }

    pub(in crate::basis) fn deliver_receive<R>(
        self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        mode: DeliveryMode,
        _seal: impl crate::basis::qualification::Receive,
        finish: impl FnOnce(&mut TurnAccess<'_>, Self) -> R,
    ) -> Result<R, Error> {
        let holding = self.deliver_to(held, receiver, mode)?;
        Ok(finish(held, holding))
    }

    pub(in crate::basis::pend) fn deliver_to(
        self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        mode: DeliveryMode,
    ) -> Result<Self, Error> {
        self.resolve_distribution(held)?;
        receiver.check::<Permit>(held)?;
        let pend = self.0.pend;
        let holding = match mode {
            DeliveryMode::Transfer => self.0.slot.take(held, self.0.generation),
            DeliveryMode::Share => {
                let reference = PendRef::retain(pend, held)?;
                pend.get(held)?.share()?;
                HeldPend(reference)
            }
        };
        Ok(receiver.install(held, holding))
    }

    pub(in crate::basis::pend) fn plan_root_retirement(
        self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.0.slot.plan(plan);
        self.0.pend.plan_root_retirement(plan)
    }

    /// Settle the original pooled root and last holding without relying on
    /// another allocation or consuming the holding on a rejected detach.
    pub(in crate::basis::pend) fn release_pooled_root_locked(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.0.check_holding(held)?;
        let target = self.0.pend;
        let node = target.get(held)?;
        if node.parent().is_some() {
            return Err(Error::Receiver);
        }
        if node.holding_count() != 1 || !node.can_reclaim() {
            return Err(Error::References);
        }
        let origin = node.origin();
        if let Some(origin) = origin {
            origin.check_reclaim(held)?;
        }

        target.detach_holding(held, self.0.slot, self.0.generation)?;
        self.release_locked(held)
            .expect("preflighted last pooled holding");
        if let Some(origin) = origin {
            origin.release_root(held, target);
        }
        Ok(())
    }

    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.check_holding(held)?;
        self.0.pend.consume(held)?;
        let _settled = self.0.slot.take(held, self.0.generation);
        Ok(())
    }

    pub fn release(self) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_release(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| self.release_locked(held))?
    }

    /// Retain the original storage for a scoped observation. The borrow is
    /// returned on scope exit and cannot escape. An unsafe stack-abandonment
    /// entry must not cover this scope.
    pub fn with_borrow<R>(
        self,
        mode: TurnMode,
        observe: impl FnOnce(&StorageBorrow) -> R,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.0.slot.plan(&mut plan);
        let original = self.0.pend;
        original.plan(&mut plan)?;
        let borrow = plan.acquire(mode, |held| {
            self.0.check_holding(held)?;
            StorageBorrow::retain(original, held)
        })??;
        Ok(observe(&borrow))
    }
}

impl<Permit: Copy> HoldingAccess<Permit> {
    pub(crate) fn prepare_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, Error> {
        self.resolve(held)?;
        self.0.pend.prepare_use(held, target)
    }

    pub(crate) fn prepare_use_after(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
        earlier: usize,
    ) -> Result<PreparedUse, Error> {
        self.resolve(held)?;
        self.0.pend.prepare_use_after(held, target, earlier)
    }
}

/// Evidence of an exact founding publication, retained by its actual receipt
/// owner. It neither contributes another holding nor keeps storage alive.
/// Only the original record publisher constructs it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::basis) struct RootReceipt<Permit: 'static>(HoldingAccess<Permit>);

impl<Permit: Copy> RootReceipt<Permit> {
    pub(in crate::basis::pend) fn published(holding: HoldingAccess<Permit>) -> Self {
        Self(holding)
    }

    pub(in crate::basis) fn holding(self) -> HoldingAccess<Permit> {
        self.0
    }

    pub(in crate::basis) fn revoker(self) -> super::BranchRevoker {
        super::BranchRevoker::issued(self.0.0.pend)
    }

    pub(in crate::basis) fn plan_retirement(
        self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.0.plan_root_retirement(plan)
    }

    /// The receipt owner must first recheck its exact generation. A live
    /// registered relationship refuses retirement even if the holder left.
    pub(in crate::basis) fn check_relationships(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if !self.0.0.pend.get(held)?.can_reclaim() {
            return Err(Error::References);
        }
        Ok(())
    }

    pub(in crate::basis) fn detach_empty(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.0.pend.detach_empty_root(held)
    }

    pub(in crate::basis) fn release_last(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.release_pooled_root_locked(held)
    }
}
