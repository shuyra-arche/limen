//! Exact holding locations, their generations and protected installation.
use core::{any::TypeId, marker::PhantomData};

use super::super::{Error, location::PendLocator, reference::PendRef};
#[cfg(test)]
use super::DeliveryMode;
use super::HoldingAccess;
#[cfg(test)]
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
use crate::utils::{
    identity::treaty::{Generation, LocalPosition},
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

pub struct HoldingPosition(LocalPosition<PositionState>);

enum PositionState {
    Vacant,
    Reserved,
    Held(PendRef<HoldingPosition>),
}

impl HoldingPosition {
    pub(in crate::basis) const EMPTY: Self = Self(LocalPosition {
        audience: (),
        generation: None,
        state: PositionState::Vacant,
    });

    #[cfg(test)]
    pub(in crate::basis) const EXHAUSTED: Self = Self(LocalPosition {
        audience: (),
        generation: Some(Generation::LAST),
        state: PositionState::Vacant,
    });

    pub(in crate::basis) fn is_vacant(&self) -> bool {
        matches!(self.0.state, PositionState::Vacant)
    }

    pub(in crate::basis) fn next_generation(&self) -> Result<Generation, Error> {
        if !self.is_vacant() {
            return Err(Error::Installed);
        }
        self.0.next_generation().ok_or(Error::IdentityExhausted)
    }

    pub(in crate::basis) fn generation(&self) -> Option<Generation> {
        self.0.generation
    }

    pub(in crate::basis) fn reserve(&mut self, generation: Generation) {
        assert_eq!(self.next_generation(), Ok(generation));
        self.0.advance(generation, PositionState::Reserved);
    }

    pub(in crate::basis) fn is_reserved(&self) -> bool {
        matches!(self.0.state, PositionState::Reserved)
    }

    pub(in crate::basis) fn cancel_reservation(&mut self) {
        assert!(self.is_reserved());
        self.0.state = PositionState::Vacant;
    }

    pub(in crate::basis) fn withdraw(
        &mut self,
        generation: Generation,
    ) -> Result<PendRef<HoldingPosition>, Error> {
        if self.0.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        if !matches!(self.0.state, PositionState::Held(_)) {
            return Err(Error::Exhausted);
        }
        let PositionState::Held(holding) =
            core::mem::replace(&mut self.0.state, PositionState::Vacant)
        else {
            unreachable!()
        };
        Ok(holding)
    }

    pub(in crate::basis) fn accept(
        &mut self,
        generation: Generation,
        holding: PendRef<HoldingPosition>,
    ) {
        match self.0.state {
            PositionState::Vacant => assert_eq!(self.next_generation(), Ok(generation)),
            PositionState::Reserved => assert_eq!(self.0.generation, Some(generation)),
            PositionState::Held(_) => unreachable!("preflighted holding position"),
        }
        self.0.generation = Some(generation);
        self.0.state = PositionState::Held(holding);
    }

    pub(in crate::basis) fn holding(&self) -> Option<&PendRef<HoldingPosition>> {
        if let PositionState::Held(holding) = &self.0.state {
            Some(holding)
        } else {
            None
        }
    }
}

/// Only Pend may borrow the owner’s slot for installation or settlement.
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

    fn resolve_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a mut HoldingPosition, Error>;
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
        PreparedPosition::vacant(self, held)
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

    fn resolve_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a mut HoldingPosition, Error> {
        self.position(held, epoch, index)
    }
}

/// A local key carries neither a resolver nor authority.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) struct Position {
    epoch: Option<Generation>,
    index: usize,
    generation: Generation,
}

impl Position {
    pub(in crate::basis) fn single(generation: Generation) -> Self {
        Self {
            epoch: None,
            index: 0,
            generation,
        }
    }

    pub(in crate::basis) fn indexed(
        epoch: Generation,
        index: usize,
        generation: Generation,
    ) -> Self {
        Self {
            epoch: Some(epoch),
            index,
            generation,
        }
    }
}

impl dyn HoldingOwner {
    fn resolve<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        key: Position,
    ) -> Result<&'a mut HoldingPosition, Error> {
        self.resolve_position(held, key.epoch, key.index, PositionSeal(()))
    }

    pub(in crate::basis) fn reserved(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        let position = self.resolve(held, key)?;
        if position.generation() != Some(key.generation) || !position.is_reserved() {
            return Err(Error::Receiver);
        }
        Ok(PreparedPosition {
            owner: self,
            position: key,
            admission: PositionAdmission::Reserved,
        })
    }

    pub(in crate::basis::pend) fn reference<'a>(
        &'static self,
        key: Position,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a PendRef<HoldingPosition>, Error> {
        let position = self.resolve(held, key)?;
        if position.generation() != Some(key.generation) {
            return Err(Error::Receiver);
        }
        position.holding().ok_or(Error::Exhausted)
    }

    pub(in crate::basis) fn release(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
        pend: PendLocator,
    ) -> Result<(), Error> {
        if self.reference(key, held)?.locator() != pend {
            return Err(Error::Receiver);
        }
        pend.consume(held)?;
        let _settled = self.take(key, held);
        Ok(())
    }

    pub(super) fn take(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
    ) -> PendRef<HoldingPosition> {
        self.resolve(held, key)
            .expect("protected owner")
            .withdraw(key.generation)
            .expect("checked holding position")
    }

    pub(super) fn check_source(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.check_distribution(held, key.epoch)
    }
}

enum PositionAdmission {
    Vacant,
    Reserved,
}

pub(crate) struct PreparedPosition {
    owner: &'static dyn HoldingOwner,
    position: Position,
    admission: PositionAdmission,
}

impl PreparedPosition {
    pub(in crate::basis) fn vacant(
        owner: &'static dyn HoldingOwner,
        held: &mut TurnAccess<'_>,
    ) -> Result<Self, Error> {
        let generation = owner
            .resolve_position(held, None, 0, PositionSeal(()))?
            .next_generation()?;
        Ok(Self {
            owner,
            position: Position::single(generation),
            admission: PositionAdmission::Vacant,
        })
    }

    pub(in crate::basis) fn check<Permit: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if !self.owner.accepts_permit(TypeId::of::<Permit>()) {
            return Err(Error::Receiver);
        }
        let generation = self.position.generation;
        let state = self.owner.resolve(held, self.position)?;
        match self.admission {
            PositionAdmission::Vacant if state.next_generation() == Ok(generation) => Ok(()),
            PositionAdmission::Reserved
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
        holding: PendRef<HoldingPosition>,
    ) -> HoldingAccess<Permit> {
        let access = holding
            .access(self.owner, self.position)
            .expect("original holding type");
        self.owner
            .resolve(held, self.position)
            .expect("preflighted receive position")
            .accept(self.position.generation, holding);
        access
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/pend/holding.rs"]
mod tests;
