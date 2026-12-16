//! Exact holding locations, their generations and protected installation.
use core::{any::TypeId, marker::PhantomData, ptr};

use super::super::{
    Error,
    location::PendLocator,
    reference::{HoldingLocator, PendRef},
};
#[cfg(test)]
use super::DeliveryMode;
use super::{HeldPend, HoldingAccess};
#[cfg(test)]
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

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

    pub(in crate::basis) fn holding(&self) -> Option<&HeldPend> {
        if let PositionState::Held(holding) = &self.state {
            Some(holding)
        } else {
            None
        }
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
        plan.include(&self.state);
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

    pub(in crate::basis::pend) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
    }

    pub(in crate::basis::pend) fn get(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<PendLocator, Error> {
        Ok(self.reference(held, generation)?.locator())
    }

    pub(in crate::basis::pend) fn reference<'a>(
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

    /// The owner has checked the caller. Match its original installation
    /// under the same Turn before consuming the contribution, even on close.
    pub(in crate::basis) fn release(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        pend: PendLocator,
    ) -> Result<(), Error> {
        if self.get(held, generation)? != pend {
            return Err(Error::Receiver);
        }
        pend.consume(held)?;
        let _settled = self.take(held, generation);
        Ok(())
    }

    pub(in crate::basis::pend) fn take(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> HeldPend {
        self.storage
            .withdraw(held, self.epoch, self.index, generation, PositionSeal(()))
            .expect("checked holding position")
    }

    pub(super) fn check_distribution(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.storage.check_distribution(held, self.epoch)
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

    pub(in crate::basis::pend) fn install<Permit: Copy>(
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

#[cfg(test)]
#[path = "../../../../tests/basis/pend/holding.rs"]
mod tests;
