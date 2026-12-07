//! Linear installed holdings and their exact receive positions.

use core::{any::TypeId, marker::PhantomData, ptr};

use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::branch::UseTarget;
use super::branch::{AUTHORITY_TURNS, CHAIN_TURNS};

use super::{
    Error,
    location::{PendId, PendLocator},
    reference::{HoldingLocator, PendRef, StorageBorrow},
};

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

pub struct HoldingPosition {
    generation: Option<Generation>,
    state: PositionState,
}

enum PositionState {
    Vacant,
    Reserved,
    Held(HeldPend),
}

impl HoldingPosition {
    pub(in crate::basis) const EMPTY: Self = Self {
        generation: None,
        state: PositionState::Vacant,
    };

    #[cfg(test)]
    pub(in crate::basis) const EXHAUSTED: Self = Self {
        generation: Some(Generation::LAST),
        state: PositionState::Vacant,
    };

    pub(in crate::basis) fn is_vacant(&self) -> bool {
        matches!(self.state, PositionState::Vacant)
    }

    pub(in crate::basis) fn next_generation(&self) -> Result<Generation, Error> {
        if !self.is_vacant() {
            return Err(Error::Installed);
        }
        Generation::next(self.generation).ok_or(Error::IdentityExhausted)
    }

    pub(in crate::basis) fn generation(&self) -> Option<Generation> {
        self.generation
    }

    pub(in crate::basis) fn reserve(&mut self, generation: Generation) {
        assert_eq!(self.next_generation(), Ok(generation));
        self.generation = Some(generation);
        self.state = PositionState::Reserved;
    }

    pub(in crate::basis) fn is_reserved(&self) -> bool {
        matches!(self.state, PositionState::Reserved)
    }

    pub(in crate::basis) fn cancel_reservation(&mut self) {
        assert!(self.is_reserved());
        self.state = PositionState::Vacant;
    }

    pub(in crate::basis) fn withdraw(&mut self, generation: Generation) -> Result<HeldPend, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        if !matches!(self.state, PositionState::Held(_)) {
            return Err(Error::Exhausted);
        }
        let PositionState::Held(holding) =
            core::mem::replace(&mut self.state, PositionState::Vacant)
        else {
            unreachable!()
        };
        Ok(holding)
    }

    pub(in crate::basis) fn accept(&mut self, generation: Generation, holding: HeldPend) {
        match self.state {
            PositionState::Vacant => assert_eq!(self.next_generation(), Ok(generation)),
            PositionState::Reserved => assert_eq!(self.generation, Some(generation)),
            PositionState::Held(_) => unreachable!("preflighted holding position"),
        }
        self.generation = Some(generation);
        self.state = PositionState::Held(holding);
    }

    fn holding(&self) -> Option<&HeldPend> {
        if let PositionState::Held(holding) = &self.state {
            Some(holding)
        } else {
            None
        }
    }

    pub(in crate::basis) fn observe(&self, position: PositionRef) -> Option<ErasedHoldingRef> {
        Some(ErasedHoldingRef {
            position,
            generation: self.generation?,
            pend: self.holding()?.0.locator(),
        })
    }
}

/// Only Pend may invoke the raw position mutation methods.
pub(in crate::basis) struct PositionSeal(());

pub(in crate::basis) trait HoldingOwner:
    Sync + crate::basis::qualification::HoldingOwner
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    /// Typed owners constrain the accepted permit before any contribution
    /// moves; an erased Cage handle accepts the actual delivered type.
    fn accepts_permit(&self, permit: TypeId) -> bool;
    /// Recheck the source owner's distribution gate under the planned position Turn.
    fn check_distribution(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<(), Error>;

    fn inspect<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a HoldingPosition, Error>;

    fn withdraw(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        _seal: PositionSeal,
    ) -> Result<HeldPend, Error>;

    /// The caller preflighted the exact vacant or reserved position under this Turn.
    fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        holding: HeldPend,
        _seal: PositionSeal,
    );
}

/// An independent typed receive position. It owns only a holding, not
/// a record, its allocation, or a retirement receipt.
pub struct HoldingSlot<Permit> {
    state: TurnLock<HoldingPosition>,
    permit: PhantomData<fn() -> Permit>,
}

impl<Permit: 'static> HoldingSlot<Permit> {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(HoldingPosition::EMPTY),
            permit: PhantomData,
        }
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.state);
    }

    pub(crate) fn prepare(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        PositionRef::new(self, None, 0).prepare(held)
    }

    fn position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error> {
        if epoch.is_some() || index != 0 {
            return Err(Error::Receiver);
        }
        held.access(&self.state).ok_or(Error::Protection)
    }
}

impl<Permit: 'static> Default for HoldingSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Permit: 'static> HoldingOwner for HoldingSlot<Permit> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        HoldingSlot::plan(self, plan);
    }

    fn accepts_permit(&self, permit: TypeId) -> bool {
        permit == TypeId::of::<Permit>()
    }

    fn check_distribution(
        &'static self,
        _held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<(), Error> {
        if epoch.is_some() {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn inspect<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a HoldingPosition, Error> {
        self.position(held, epoch, index).map(|position| &*position)
    }

    fn withdraw(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        _seal: PositionSeal,
    ) -> Result<HeldPend, Error> {
        self.position(held, epoch, index)?.withdraw(generation)
    }

    fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        holding: HeldPend,
        _seal: PositionSeal,
    ) {
        assert!(holding.0.locator().has_permit::<Permit>());
        self.position(held, epoch, index)
            .expect("protected direct holding")
            .accept(generation, holding);
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct PositionRef {
    storage: &'static dyn HoldingOwner,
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
    pub(in crate::basis) const fn new(
        storage: &'static dyn HoldingOwner,
        epoch: Option<Generation>,
        index: usize,
    ) -> Self {
        Self {
            storage,
            epoch,
            index,
        }
    }

    pub(in crate::basis) fn reserved(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<PreparedPosition, Error> {
        let position = self
            .storage
            .inspect(held, self.epoch, self.index, PositionSeal(()))?;
        if position.generation != Some(generation) || !position.is_reserved() {
            return Err(Error::Receiver);
        }
        Ok(PreparedPosition {
            position: self,
            admission: PositionAdmission::Reserved(generation),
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
        Ok(self.reference(held, generation)?.locator())
    }

    pub(super) fn reference<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a PendRef, Error> {
        let position = self
            .storage
            .inspect(held, self.epoch, self.index, PositionSeal(()))?;
        if position.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        Ok(&position.holding().ok_or(Error::Exhausted)?.0)
    }

    pub(super) fn take(self, held: &mut TurnAccess<'_>, generation: Generation) -> HeldPend {
        self.storage
            .withdraw(held, self.epoch, self.index, generation, PositionSeal(()))
            .expect("checked holding position")
    }

    pub(in crate::basis) fn prepare(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        let generation = self
            .storage
            .inspect(held, self.epoch, self.index, PositionSeal(()))?
            .next_generation()?;
        Ok(PreparedPosition {
            position: self,
            admission: PositionAdmission::Vacant(generation),
        })
    }
}

enum PositionAdmission {
    Vacant(Generation),
    Reserved(Generation),
}

pub(crate) struct PreparedPosition {
    position: PositionRef,
    admission: PositionAdmission,
}

impl PreparedPosition {
    /// Recheck the precise admission shape and owner type before a source
    /// holding is moved or new record/edge material is published.
    pub(in crate::basis) fn check<Permit: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let original = self.position;
        if !original.storage.accepts_permit(TypeId::of::<Permit>()) {
            return Err(Error::Receiver);
        }
        let state =
            original
                .storage
                .inspect(held, original.epoch, original.index, PositionSeal(()))?;
        match self.admission {
            PositionAdmission::Vacant(generation) if state.next_generation() == Ok(generation) => {
                Ok(())
            }
            PositionAdmission::Reserved(generation)
                if state.is_reserved() && state.generation() == Some(generation) =>
            {
                Ok(())
            }
            _ => Err(Error::Receiver),
        }
    }

    pub(super) fn install<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HeldPend,
    ) -> HoldingAccess<Permit> {
        let pend = holding.0.locator();
        assert!(pend.has_permit::<Permit>(), "original holding type");
        let generation = match self.admission {
            PositionAdmission::Vacant(generation) | PositionAdmission::Reserved(generation) => {
                generation
            }
        };
        self.position.storage.accept(
            held,
            self.position.epoch,
            self.position.index,
            generation,
            holding,
            PositionSeal(()),
        );
        HoldingAccess(HoldingLocator {
            slot: self.position,
            generation,
            pend,
            permit: core::marker::PhantomData,
        })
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

    pub(super) fn resolve_distribution_with_depth(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(Permit, usize), Error> {
        self.0.check_holding(held)?;
        let (_, depth) = self.0.pend.check_ancestry(held, true)?;
        let slot = self.0.slot;
        slot.storage.check_distribution(held, slot.epoch)?;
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

    pub(super) fn deliver_to(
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

    pub(super) fn plan_root_retirement(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.slot.plan(plan);
        self.0.pend.plan_root_retirement(plan)
    }

    /// Settle the original pooled root and last holding without relying on
    /// another allocation or consuming the holding on a rejected detach.
    pub(super) fn release_pooled_root_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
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
        self.0.slot.get(held, self.0.generation)?.consume(held)?;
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
    ) -> Result<super::branch::PreparedUse, Error> {
        self.resolve(held)?;
        self.0.pend.prepare_use(held, target)
    }

    pub(crate) fn prepare_use_after(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
        earlier: usize,
    ) -> Result<super::branch::PreparedUse, Error> {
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
    pub(super) fn published(holding: HoldingAccess<Permit>) -> Self {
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

#[cfg(test)]
#[path = "../../../tests/basis/pend/holding.rs"]
mod tests;
