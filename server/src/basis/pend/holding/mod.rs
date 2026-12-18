//! Linear installed holdings and their exact receive positions.
use super::{
    AUTHORITY_TURNS, CHAIN_TURNS, Error, PendLocator,
    branch::{PreparedUse, UseTarget},
    reference::{Observe, StorageBorrow},
};
use crate::utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace};

mod position;
pub use position::HoldingSlot;
pub(crate) use position::PreparedPosition;
pub(in crate::basis) use position::{HoldingOwner, HoldingPosition, Position, PositionSeal};

/// The holding position and authority chain, without allocating edge material.
pub(crate) const HOLDING_AUTHORITY_TURNS: usize = 1 + AUTHORITY_TURNS;
/// The holding path and the edge supply needed for derivation or registration.
pub(crate) const HOLDING_TURNS: usize = 1 + CHAIN_TURNS;

/// One original stable Node pin per branch on the complete authority path.
pub(crate) const HOLDING_PINS: usize = super::branch::MAX_DEPTH;

pub use super::reference::HoldingAccess;

/// Linear membership in the Node's holding count. Only publication or
/// Share can add a member. Transfer moves the original without changing
/// that count. All later access must plan the exact Pool publication.
pub(in crate::basis) struct Installed(pub(super) PendLocator);

impl Installed {
    pub(in crate::basis) fn locator(&self) -> PendLocator {
        self.0
    }

    /// Project the owner's checked local identity. Acting on this result
    /// still requires the same position, generation and Pend under protection.
    pub(in crate::basis) fn access<Permit: Copy + 'static>(
        &self,
        owner: &'static dyn HoldingOwner,
        slot: Position,
    ) -> Option<HoldingAccess<Permit>> {
        if !self.0.has_permit::<Permit>() {
            return None;
        }
        Some(HoldingAccess {
            owner,
            slot,
            pend: self.locator(),
            permit: core::marker::PhantomData,
        })
    }
}

pub(crate) enum DeliveryMode {
    Share,
    Transfer,
}

impl<Permit: Copy> HoldingAccess<Permit> {
    pub fn reference(self) -> HoldingAccess<Permit, Observe> {
        HoldingAccess {
            owner: self.owner,
            slot: self.slot,
            pend: self.pend,
            permit: core::marker::PhantomData,
        }
    }

    pub(crate) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.owner.plan(plan);
        self.pend.plan(plan)
    }

    pub(crate) fn resolve_distribution(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.resolve_distribution_with_depth(held)
            .map(|(permit, _)| permit)
    }

    pub(in crate::basis::pend) fn resolve_distribution_with_depth(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(Permit, usize), Error> {
        self.check_holding(held)?;
        let (_, depth) = self.pend.check_ancestry(held, true)?;
        self.owner.check_source(self.slot, held)?;
        Ok((self.pend.authority::<Permit>(held)?, depth))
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
        let pend = self.pend;
        let holding = match mode {
            DeliveryMode::Transfer => self.owner.take(self.slot, held),
            DeliveryMode::Share => {
                pend.get(held)?.share()?;
                Installed(pend)
            }
        };
        Ok(receiver.install(held, holding))
    }

    /// Settle the original pooled root and last holding without relying on
    /// another allocation or consuming the holding on a rejected detach.
    pub(in crate::basis) fn release_pooled_root_locked(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.check_holding(held)?;
        let target = self.pend;
        let node = target.get(held)?;
        if node.parent().is_some() {
            return Err(Error::Receiver);
        }
        if node.holding_count() != 1 || !node.can_reclaim() {
            return Err(Error::References);
        }
        let source = node.settlement();
        source.check_reclaim(held, target)?;

        // The directory and the exact Node pin protect the final removal.
        // Busy or an outstanding borrow leaves the original installation intact.
        target.detach_record(held)?;
        self.release_locked(held)
            .expect("preflighted last pooled holding");
        source.finish_reclaim(held, target);
        Ok(())
    }

    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.owner.release(self.slot, held, self.pend)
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
        self.owner.plan(&mut plan);
        let original = self.pend;
        original.plan(&mut plan)?;
        let borrow = plan.acquire(mode, |held| {
            self.check_holding(held)?;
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
        self.pend.prepare_use(held, target)
    }

    /// Count only earlier edges on this exact branch. Peers on the same
    /// physical pool have their own ordinal spaces.
    pub(crate) fn prepare_use_after<'a>(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
        earlier: impl Iterator<Item = &'a PreparedUse>,
    ) -> Result<PreparedUse, Error> {
        self.resolve(held)?;
        let branch = self.pend_id();
        let count = earlier.filter(|edge| edge.pend_id() == branch).count();
        self.pend.prepare_use_after(held, target, count)
    }
}

impl super::PendLocator {
    pub(in crate::basis) fn plan_received(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan_edges(plan);
        self.plan_chain(plan)
    }
    pub(in crate::basis) fn check_relationships(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if !self.get(held)?.can_reclaim() {
            return Err(Error::References);
        }
        Ok(())
    }
    pub(in crate::basis) fn revoke_received(
        self,
        _seal: impl crate::basis::qualification::RevokeReceived,
    ) -> Result<super::Sweep, Error> {
        super::BranchRevoker::issued(self).revoke()
    }
}

impl<Permit: Copy> HoldingAccess<Permit> {
    pub(in crate::basis) fn installed(self) -> super::PendLocator {
        self.pend
    }
}
