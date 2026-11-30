//! Exact holding observations and counted storage borrows.

use super::*;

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

impl<Permit: Copy> HoldingLocator<Permit> {
    pub fn pend_id(self) -> PendId {
        let id = self.pend.0.id();
        PendId {
            position: id.position,
            generation: id.generation,
        }
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.slot.plan(plan);
        self.pend.0.plan_chain(plan)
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
        self.pend.0.check_chain(held)?;
        self.pend.ledger::<Permit>(held)?.resolve()
    }
}

/// Storage retention limited to the scope of `HoldingAccess::with_borrow`.
pub struct StorageBorrow(pub(super) BranchLocator);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordObservation {
    pub holdings: usize,
    pub revoked: bool,
}

impl StorageBorrow {
    pub fn observe(&self) -> Result<RecordObservation, Error> {
        self.0.storage.observe(self.0.generation)
    }
}

impl Drop for StorageBorrow {
    fn drop(&mut self) {
        self.0.storage.references().fetch_sub(1, Ordering::Release);
    }
}
