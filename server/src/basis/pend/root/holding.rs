//! A linear Pend holding and an observation of its exact position.

use core::any::Any;

use super::*;

/// A resident Pend can settle its holding without knowing the resource domain.
pub(super) trait PendStorage: Any + Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut Branch, Error>;
    fn is_shut(&self, generation: Generation) -> Result<bool, Error>;
    fn parent(&self, generation: Generation) -> Result<Option<BranchRef>, Error>;
    fn references(&self) -> &AtomicUsize;
    fn observe(&self, generation: Generation) -> Result<RootObservation, Error>;
    fn consume(&self, held: &mut TurnAccess<'_>, generation: Generation) -> Result<(), Error>;
}

impl<Permit: Copy + Send> PendStorage for RootSlot<Permit> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        RootSlot::plan(self, plan);
    }

    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut Branch, Error> {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        slot.pend(generation)?;
        Ok(&mut slot.branch)
    }

    fn is_shut(&self, generation: Generation) -> Result<bool, Error> {
        self.0.acquire(|slot| {
            slot.pend(generation)?;
            Ok(slot.branch.check_open().is_err())
        })?
    }

    fn parent(&self, generation: Generation) -> Result<Option<BranchRef>, Error> {
        self.0.acquire(|slot| {
            slot.pend(generation)?;
            slot.branch.check_open()?;
            Ok(slot.branch.parent)
        })?
    }

    fn references(&self) -> &AtomicUsize {
        &self.1
    }

    fn observe(&self, generation: Generation) -> Result<RootObservation, Error> {
        self.0.acquire(|slot| {
            Ok(RootObservation {
                holdings: slot.pend(generation)?.holding_count(),
                revoked: slot.branch.check_open() == Err(Error::Revoked),
            })
        })?
    }

    fn consume(&self, held: &mut TurnAccess<'_>, generation: Generation) -> Result<(), Error> {
        held.access(&self.0)
            .ok_or(Error::Protection)?
            .pend_mut(generation)?
            .consume()?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PendRef(pub(super) BranchRef);

impl PendRef {
    pub(super) fn consume(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.storage.consume(held, self.0.generation)
    }

    #[cfg(any(limen_cooperative, test))]
    fn storage<Permit: Copy>(self) -> Option<&'static RootSlot<Permit>> {
        let storage: &'static dyn Any = self.0.storage;
        storage.downcast_ref()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn ledger<'a, Permit: Copy + 'static>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut Pend<Permit>, Error> {
        let storage = self.storage::<Permit>().ok_or(Error::Receiver)?;
        held.access(&storage.0)
            .ok_or(Error::Protection)?
            .pend_mut(self.0.generation)
    }
}

/// Exactly one contribution to the original Pend's holding count. Moving it
/// between positions preserves that contribution. Only Pend may create it
/// or end its contribution under the original ledger's Turn.
pub(super) struct HeldPend(pub(super) PendRef);

pub(in crate::basis) struct HoldingPosition {
    generation: Option<Generation>,
    holding: Option<HeldPend>,
}

impl HoldingPosition {
    pub(in crate::basis) const EMPTY: Self = Self {
        generation: None,
        holding: None,
    };

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn is_vacant(&self) -> bool {
        self.holding.is_none()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn next_generation(&self) -> Result<Generation, Error> {
        if self.holding.is_some() {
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
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn observe(&self, position: PositionRef) -> Option<ErasedHoldingRef> {
        Some(ErasedHoldingRef {
            position,
            generation: self.generation?,
            pend: self.holding.as_ref()?.0,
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

impl<Permit: Copy + Send> PositionAccess for RootSlot<Permit> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        RootSlot::plan(self, plan);
    }

    fn position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error> {
        assert_eq!((epoch, index), (None, 0));
        Ok(&mut held.access(&self.0).ok_or(Error::Protection)?.holding)
    }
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
        if position.generation != Some(generation) || !position.is_vacant() {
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
    ) -> Result<PendRef, Error> {
        let position = self.storage.position(held, self.epoch, self.index)?;
        if position.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        Ok(position.holding.as_ref().ok_or(Error::Exhausted)?.0)
    }

    pub(super) fn take(self, held: &mut TurnAccess<'_>) -> HeldPend {
        self.storage
            .position(held, self.epoch, self.index)
            .expect("checked holding position")
            .holding
            .take()
            .expect("checked holding")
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
    ) -> RootHolding<Permit> {
        let pend = holding.0;
        assert!(pend.storage::<Permit>().is_some(), "original holding type");
        let position = self
            .position
            .storage
            .position(held, self.position.epoch, self.position.index)
            .expect("protected holding position");
        assert!(position.is_vacant(), "preflighted holding position");
        position.generation = Some(self.generation);
        position.holding = Some(holding);
        RootHolding(RootRef {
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
    pend: PendRef,
}

#[cfg(limen_cooperative)]
impl ErasedHoldingRef {
    pub(in crate::basis) fn typed<Permit: Copy>(self) -> Option<RootHolding<Permit>> {
        self.pend.storage::<Permit>()?;
        Some(RootHolding(RootRef {
            slot: self.position,
            generation: self.generation,
            pend: self.pend,
            permit: core::marker::PhantomData,
        }))
    }

    pub(in crate::basis) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.position.plan(plan);
        self.pend.0.plan(plan);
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
