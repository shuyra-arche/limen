//! Linear installed holdings and their exact receive positions.

use core::ptr;

use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

#[cfg(any(limen_cooperative, test))]
use super::{
    branch::{MAX_DEPTH, Registration, UseTarget},
    record::DirectSlot,
};

use super::{
    Error,
    branch::BranchId,
    record::{PendId, PendLocator},
    reference::{HoldingLocator, StorageBorrow},
};

/// A separate holding position and all records in its ancestry.
#[cfg(any(limen_cooperative, test))]
pub(crate) const HOLDING_TURNS: usize = 1 + MAX_DEPTH;

/// Exactly one contribution to the original Pend's holding count. Moving it
/// between positions preserves that contribution. Only Pend may create it
/// or end its contribution under the original ledger's Turn.
pub(super) struct HeldPend(pub(super) PendLocator);

pub struct HoldingPosition {
    generation: Option<Generation>,
    state: PositionState,
}

enum PositionState {
    Vacant,
    #[cfg(limen_cooperative)]
    Reserved,
    #[cfg_attr(
        not(any(limen_cooperative, test)),
        expect(dead_code, reason = "only cooperative targets publish branch holdings")
    )]
    Held(HeldPend),
}

impl HoldingPosition {
    pub(in crate::basis) const EMPTY: Self = Self {
        generation: None,
        state: PositionState::Vacant,
    };

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn is_vacant(&self) -> bool {
        matches!(self.state, PositionState::Vacant)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn next_generation(&self) -> Result<Generation, Error> {
        if !self.is_vacant() {
            return Err(Error::Installed);
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn generation(&self) -> Option<Generation> {
        self.generation
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn reserve(&mut self, generation: Generation) {
        assert_eq!(self.next_generation(), Ok(generation));
        self.generation = Some(generation);
        self.state = PositionState::Reserved;
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn is_reserved(&self) -> bool {
        matches!(self.state, PositionState::Reserved)
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn cancel_reservation(&mut self) {
        assert!(self.is_reserved());
        self.state = PositionState::Vacant;
    }

    fn holding(&self) -> Option<&HeldPend> {
        if let PositionState::Held(holding) = &self.state {
            Some(holding)
        } else {
            None
        }
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn observe(&self, position: PositionRef) -> Option<ErasedHoldingRef> {
        Some(ErasedHoldingRef {
            position,
            generation: self.generation?,
            pend: self.holding()?.0,
        })
    }
}

pub(in crate::basis) trait PositionAccess: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error>;
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct PositionRef {
    storage: &'static dyn PositionAccess,
    epoch: Option<Generation>,
    index: usize,
}

impl PartialEq for PositionRef {
    fn eq(&self, other: &Self) -> bool {
        ptr::addr_eq(self.storage, other.storage)
            && self.epoch == other.epoch
            && self.index == other.index
    }
}

impl PositionRef {
    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) const fn new(
        storage: &'static dyn PositionAccess,
        epoch: Option<Generation>,
        index: usize,
    ) -> Self {
        Self {
            storage,
            epoch,
            index,
        }
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn reserved(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<Installation, Error> {
        let position = self.storage.position(held, self.epoch, self.index)?;
        if position.generation != Some(generation) || !position.is_reserved() {
            return Err(Error::Receiver);
        }
        Ok(Installation {
            position: self,
            generation,
        })
    }

    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
    }

    pub(super) fn get(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<PendLocator, Error> {
        let position = self.storage.position(held, self.epoch, self.index)?;
        if position.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        Ok(position.holding().ok_or(Error::Exhausted)?.0)
    }

    pub(super) fn take(self, held: &mut TurnAccess<'_>) -> HeldPend {
        let position = self
            .storage
            .position(held, self.epoch, self.index)
            .expect("checked holding position");
        let PositionState::Held(holding) =
            core::mem::replace(&mut position.state, PositionState::Vacant)
        else {
            unreachable!("checked holding")
        };
        holding
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn prepare(self, held: &mut TurnAccess<'_>) -> Result<Installation, Error> {
        let generation = self
            .storage
            .position(held, self.epoch, self.index)?
            .next_generation()?;
        Ok(Installation {
            position: self,
            generation,
        })
    }
}

#[cfg(any(limen_cooperative, test))]
pub(in crate::basis) struct Installation {
    position: PositionRef,
    generation: Generation,
}

#[cfg(any(limen_cooperative, test))]
impl Installation {
    pub(super) fn install<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HeldPend,
    ) -> HoldingAccess<Permit> {
        let pend = holding.0;
        assert!(pend.has_permit::<Permit>(), "original holding type");
        let position = self
            .position
            .storage
            .position(held, self.position.epoch, self.position.index)
            .expect("protected holding position");
        match position.state {
            PositionState::Vacant => assert_eq!(position.next_generation(), Ok(self.generation)),
            #[cfg(limen_cooperative)]
            PositionState::Reserved => assert_eq!(position.generation, Some(self.generation)),
            PositionState::Held(_) => unreachable!("preflighted holding position"),
        }
        position.generation = Some(self.generation);
        position.state = PositionState::Held(holding);
        HoldingAccess(HoldingLocator {
            slot: self.position,
            generation: self.generation,
            pend,
            permit: core::marker::PhantomData,
        })
    }
}

/// An exact position observation. A typed projection checks the original
/// storage's type and still needs the original position in the final Turn.
#[cfg(limen_cooperative)]
#[derive(Clone, Copy, PartialEq)]
pub(in crate::basis) struct ErasedHoldingRef {
    position: PositionRef,
    generation: Generation,
    pend: PendLocator,
}

#[cfg(limen_cooperative)]
impl ErasedHoldingRef {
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

    pub(in crate::basis) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.position.plan(plan);
        self.pend.plan(plan);
    }

    pub(in crate::basis) fn release(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if self.position.get(held, self.generation)? != self.pend {
            return Err(Error::Receiver);
        }
        self.pend.consume(held)?;
        let _settled = self.position.take(held);
        Ok(())
    }
}

#[cfg(any(limen_cooperative, test))]
pub(crate) enum DeliveryMode {
    Share,
    Transfer,
}

/// Acting access to one exact installation. Copying this locator does not
/// add another contribution to the original ledger.
pub struct HoldingAccess<Permit: 'static>(pub(super) HoldingLocator<Permit>);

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

    pub fn branch_id(self) -> BranchId {
        self.0.pend.branch().id()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.plan(plan)
    }

    pub(crate) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.slot.plan(plan);
        self.0.pend.plan(plan);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.0.resolve(held)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn deliver(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static DirectSlot<Permit>,
        mode: DeliveryMode,
    ) -> Result<Self, Error>
    where
        Permit: Send,
    {
        let receiver = PositionRef::new(receiver, None, 0).prepare(held)?;
        self.deliver_to(held, receiver, mode)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn deliver_to(
        self,
        held: &mut TurnAccess<'_>,
        receiver: Installation,
        mode: DeliveryMode,
    ) -> Result<Self, Error> {
        self.resolve(held)?;
        let pend = self.0.pend;
        let holding = match mode {
            DeliveryMode::Transfer => self.0.slot.take(held),
            DeliveryMode::Share => {
                pend.ledger::<Permit>(held)?.share()?;
                HeldPend(pend)
            }
        };
        Ok(receiver.install(held, holding))
    }

    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.check_holding(held)?;
        self.0.slot.get(held, self.0.generation)?.consume(held)?;
        let _settled = self.0.slot.take(held);
        Ok(())
    }

    pub fn release(self) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan_release(&mut plan);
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
        let mut plan = work.plan();
        self.0.slot.plan(&mut plan);
        let original = self.0.pend;
        original.plan(&mut plan);
        let borrow = plan.acquire(mode, |held| {
            self.0.check_holding(held)?;
            StorageBorrow::retain(original, held)
        })??;
        Ok(observe(&borrow))
    }
}

#[cfg(any(limen_cooperative, test))]
impl<Permit: Copy> HoldingAccess<Permit> {
    #[cfg(limen_cooperative)]
    pub(crate) fn prepare_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<super::branch::PreparedUse, Error> {
        self.resolve(held)?;
        self.0.pend.branch().prepare_use(held, target)
    }

    pub(crate) fn register_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<Registration, Error> {
        self.resolve(held)?;
        Ok(self
            .0
            .pend
            .branch()
            .prepare_use(held, target)?
            .publish(held))
    }
}
