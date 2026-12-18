//! Exact holding locations, their generations and protected installation.
use core::{any::TypeId, marker::PhantomData};

use super::super::{Error, location::PendLocator};
#[cfg(test)]
use super::DeliveryMode;
use super::{HoldingAccess, Installed};
#[cfg(test)]
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
use crate::utils::{
    identity::treaty::{Generation, Key, LocalPosition, Outcome},
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

/// Pend alone can change the installed contribution. Reserved positions
/// have already spent their generation, even if publication is cancelled.
pub struct HoldingPosition(LocalPosition<Outcome<(), Installed>>);

impl HoldingPosition {
    pub(in crate::basis) const EMPTY: Self = Self(LocalPosition {
        audience: (),
        generation: None,
        state: Outcome::Vacant,
    });

    #[cfg(test)]
    pub(in crate::basis) const EXHAUSTED: Self = Self(LocalPosition {
        audience: (),
        generation: Some(Generation::LAST),
        state: Outcome::Vacant,
    });

    pub(in crate::basis) fn is_vacant(&self) -> bool {
        self.0.state.is_vacant()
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
        self.0.advance(generation, Outcome::Pending(()));
    }

    pub(in crate::basis) fn is_reserved(&self) -> bool {
        self.0.state.pending().is_some()
    }

    pub(in crate::basis) fn cancel_reservation(&mut self) {
        self.0.state.take_pending().expect("original reservation");
    }

    pub(in crate::basis) fn withdraw(
        &mut self,
        generation: Generation,
    ) -> Result<Installed, Error> {
        if self.0.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.0.state.take_ready().ok_or(Error::Exhausted)
    }

    pub(in crate::basis) fn accept(&mut self, generation: Generation, holding: Installed) {
        if self.is_reserved() {
            assert_eq!(self.0.generation, Some(generation));
            self.0.state.resolve(holding);
        } else {
            assert_eq!(self.next_generation(), Ok(generation));
            self.0.advance(generation, Outcome::Ready(holding));
        }
    }

    pub(in crate::basis) fn holding(&self) -> Option<&Installed> {
        self.0.state.ready()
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

/// Only a Cage adds an epoch and an index. A singleton keeps its
/// generation until the end of the original owner's lifetime.
pub(in crate::basis) type Position = Key<Option<Generation>>;

impl dyn HoldingOwner {
    fn resolve<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        key: Position,
    ) -> Result<&'a mut HoldingPosition, Error> {
        self.resolve_position(held, key.scope(), key.slot().index(), PositionSeal(()))
    }

    pub(in crate::basis) fn reserved(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        let position = self.resolve(held, key)?;
        if position.generation() != Some(key.generation()) || !position.is_reserved() {
            return Err(Error::Receiver);
        }
        Ok(PreparedPosition {
            owner: self,
            position: key,
            admission: PositionAdmission::Reserved,
        })
    }

    pub(in crate::basis::pend) fn check_holding(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
        pend: PendLocator,
    ) -> Result<(), Error> {
        let position = self.resolve(held, key)?;
        if position.generation() != Some(key.generation()) {
            return Err(Error::Receiver);
        }
        if position.holding().map(Installed::locator) != Some(pend) {
            return Err(Error::Exhausted);
        }
        Ok(())
    }

    pub(in crate::basis) fn release(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
        pend: PendLocator,
    ) -> Result<(), Error> {
        self.check_holding(key, held, pend)?;
        pend.consume(held)?;
        let _settled = self.take(key, held);
        Ok(())
    }

    pub(super) fn take(&'static self, key: Position, held: &mut TurnAccess<'_>) -> Installed {
        self.resolve(held, key)
            .expect("protected owner")
            .withdraw(key.generation())
            .expect("checked holding position")
    }

    pub(super) fn check_source(
        &'static self,
        key: Position,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.check_distribution(held, key.scope())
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
            position: Position::single(None, generation),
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
        let generation = self.position.generation();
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
        holding: Installed,
    ) -> HoldingAccess<Permit> {
        let access = holding
            .access(self.owner, self.position)
            .expect("original holding type");
        self.owner
            .resolve(held, self.position)
            .expect("preflighted receive position")
            .accept(self.position.generation(), holding);
        access
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/pend/holding.rs"]
mod tests;
