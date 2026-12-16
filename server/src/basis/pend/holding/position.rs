//! Exact holding locations, their generations and protected installation.
use core::{any::TypeId, marker::PhantomData, ptr};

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

/// A generation always travels with the owner that can interpret it.
/// A typed singleton needs no namespace or index.
#[derive(Clone, Copy)]
pub(in crate::basis) struct Position {
    owner: &'static dyn HoldingOwner,
    local: Option<(Generation, usize)>,
    generation: Generation,
}

impl PartialEq for Position {
    fn eq(&self, other: &Self) -> bool {
        ptr::addr_eq(self.owner, other.owner)
            && self.local == other.local
            && self.generation == other.generation
    }
}

impl Position {
    pub(in crate::basis) fn single(
        owner: &'static dyn HoldingOwner,
        generation: Generation,
    ) -> Self {
        Self {
            owner,
            local: None,
            generation,
        }
    }

    pub(in crate::basis) fn indexed(
        owner: &'static dyn HoldingOwner,
        epoch: Generation,
        index: usize,
        generation: Generation,
    ) -> Self {
        Self {
            owner,
            local: Some((epoch, index)),
            generation,
        }
    }

    fn resolve<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut HoldingPosition, Error> {
        let (epoch, index) = self.local.unzip();
        self.owner
            .resolve_position(held, epoch, index.unwrap_or(0), PositionSeal(()))
    }

    pub(in crate::basis) fn reserved(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        let position = self.resolve(held)?;
        if position.generation() != Some(self.generation) || !position.is_reserved() {
            return Err(Error::Receiver);
        }
        Ok(PreparedPosition {
            position: self,
            admission: PositionAdmission::Reserved,
        })
    }

    pub(in crate::basis::pend) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.owner.plan(plan);
    }

    pub(in crate::basis::pend) fn reference<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a PendRef<HoldingPosition>, Error> {
        let position = self.resolve(held)?;
        if position.generation() != Some(self.generation) {
            return Err(Error::Receiver);
        }
        position.holding().ok_or(Error::Exhausted)
    }

    pub(in crate::basis) fn release(
        self,
        held: &mut TurnAccess<'_>,
        pend: PendLocator,
    ) -> Result<(), Error> {
        if self.reference(held)?.locator() != pend {
            return Err(Error::Receiver);
        }
        pend.consume(held)?;
        let _settled = self.take(held);
        Ok(())
    }

    pub(super) fn take(self, held: &mut TurnAccess<'_>) -> PendRef<HoldingPosition> {
        self.resolve(held)
            .expect("protected owner")
            .withdraw(self.generation)
            .expect("checked holding position")
    }

    pub(super) fn check_distribution(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.owner
            .check_distribution(held, self.local.map(|(epoch, _)| epoch))
    }
}

enum PositionAdmission {
    Vacant,
    Reserved,
}

pub(crate) struct PreparedPosition {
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
            position: Position {
                owner,
                local: None,
                generation,
            },
            admission: PositionAdmission::Vacant,
        })
    }

    pub(in crate::basis) fn check<Permit: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if !self.position.owner.accepts_permit(TypeId::of::<Permit>()) {
            return Err(Error::Receiver);
        }
        let generation = self.position.generation;
        let state = self.position.resolve(held)?;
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
            .access(self.position)
            .expect("original holding type");
        self.position
            .resolve(held)
            .expect("preflighted receive position")
            .accept(self.position.generation, holding);
        access
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/pend/holding.rs"]
mod tests;
