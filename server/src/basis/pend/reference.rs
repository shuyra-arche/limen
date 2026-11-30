//! Exact holding observations and counted storage borrows.

use core::sync::atomic::Ordering;

#[cfg(any(limen_cooperative, test))]
use crate::metal::sync::treaty::TurnPlan;
use crate::metal::{identity::treaty::Generation, sync::treaty::TurnAccess};

use super::{
    Error,
    holding::PositionRef,
    record::{PendId, PendLocator},
};

/// An exact observation of a position, its generation and its installed
/// record. It carries no right to move or release the holding.
pub struct HoldingLocator<Permit: 'static> {
    pub(super) slot: PositionRef,
    pub(super) generation: Generation,
    pub(super) pend: PendLocator,
    pub(super) permit: core::marker::PhantomData<fn() -> Permit>,
}

impl<Permit> Clone for HoldingLocator<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for HoldingLocator<Permit> {}

impl<Permit> PartialEq for HoldingLocator<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot && self.generation == other.generation && self.pend == other.pend
    }
}

impl<Permit> Eq for HoldingLocator<Permit> {}

/// A position observation without the domain's permit type.
#[cfg(any(limen_cooperative, test))]
#[derive(Clone, Copy, PartialEq)]
pub(in crate::basis) struct ErasedLocator {
    slot: PositionRef,
    generation: Generation,
    pend: PendLocator,
}

#[cfg(any(limen_cooperative, test))]
impl Eq for ErasedLocator {}

#[cfg(any(limen_cooperative, test))]
impl ErasedLocator {
    pub(in crate::basis) fn pend_id(self) -> PendId {
        self.pend.id()
    }

    pub(in crate::basis) fn typed<Permit: Copy>(self) -> Option<HoldingLocator<Permit>> {
        self.pend.has_permit::<Permit>().then_some(HoldingLocator {
            slot: self.slot,
            generation: self.generation,
            pend: self.pend,
            permit: core::marker::PhantomData,
        })
    }
}

impl<Permit: Copy> HoldingLocator<Permit> {
    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn erase(self) -> ErasedLocator {
        ErasedLocator {
            slot: self.slot,
            generation: self.generation,
            pend: self.pend,
        }
    }

    pub fn pend_id(self) -> PendId {
        self.pend.id()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.slot.plan(plan);
        self.pend.branch().plan_chain(plan)
    }

    pub(super) fn check_holding(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let installed = self.slot.get(held, self.generation)?;
        if installed != self.pend {
            return Err(Error::Exhausted);
        }
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.check_holding(held)?;
        self.pend.branch().check_chain(held)?;
        self.pend.ledger::<Permit>(held)?.resolve()
    }
}

/// Storage retention limited to the scope of `HoldingAccess::with_borrow`.
pub struct StorageBorrow(PendLocator);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordObservation {
    pub holdings: usize,
    pub revoked: bool,
}

const REFERENCE_LIMIT: usize = 64;

impl StorageBorrow {
    pub(super) fn retain(original: PendLocator, held: &mut TurnAccess<'_>) -> Result<Self, Error> {
        original.branch().get(held)?;
        let references = original.storage.references();
        if references.load(Ordering::Relaxed) == REFERENCE_LIMIT {
            return Err(Error::References);
        }
        references.fetch_add(1, Ordering::Relaxed);
        Ok(Self(original))
    }

    pub fn observe(&self) -> Result<RecordObservation, Error> {
        self.0.storage.observe(self.0.generation)
    }
}

impl Drop for StorageBorrow {
    fn drop(&mut self) {
        self.0.storage.references().fetch_sub(1, Ordering::Release);
    }
}
