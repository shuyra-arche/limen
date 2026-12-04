//! Exact holding observations and counted storage borrows.

use core::sync::atomic::Ordering;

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

/// Exact installed holding identity, with no projection back to authority.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::basis) struct HoldingIdentity {
    slot: PositionRef,
    generation: Generation,
    pend: PendId,
}

impl Eq for HoldingIdentity {}

impl<Permit: Copy> HoldingLocator<Permit> {
    pub(in crate::basis) fn identity(self) -> HoldingIdentity {
        HoldingIdentity {
            slot: self.slot,
            generation: self.generation,
            pend: self.pend.id(),
        }
    }

    pub fn pend_id(self) -> PendId {
        self.pend.id()
    }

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

    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.check_holding(held)?;
        self.pend.branch().check_chain(held)?;
        self.pend.ledger::<Permit>(held)?.resolve()
    }
}

/// An exact, non-retaining branch locator for a resource's external grants.
/// Its only observation is whether any external holding still has this grant.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct WeakGrant<Permit: Copy + Eq + 'static>(
    PendLocator,
    core::marker::PhantomData<fn() -> Permit>,
);

impl<Permit: Copy + Eq> WeakGrant<Permit> {
    pub(crate) fn new(holding: super::HoldingAccess<Permit>) -> Self {
        Self(holding.0.pend, core::marker::PhantomData)
    }

    pub(crate) fn id(self) -> super::PendId {
        self.0.id()
    }

    /// Exhaustion, revocation and reclamation of this exact record are
    /// irreversible. A transfer preserves the ledger's holding count.
    pub(crate) fn retains(self) -> Result<bool, Error> {
        // Reclamation only needs one irreversible reason for withdrawal. A
        // snapshot that races later closure conservatively leaves the grant for
        // the next inspection. No operation is authorized by these samples.
        let mut current = self.0;
        for level in 0..self.0.depth {
            match current.storage.grant_parent(current.generation, level == 0) {
                Ok(Some(parent)) => current = parent.0,
                Ok(None) if level + 1 == self.0.depth => {
                    return match current.storage.origin(current.generation) {
                        Ok(Some(origin)) => origin.usable(),
                        Ok(None) => Ok(true),
                        Err(Error::Receiver) => Ok(false),
                        Err(error) => Err(error),
                    };
                }
                Ok(None) => return Err(Error::Protection),
                Err(Error::Receiver | Error::Exhausted | Error::Revoked) => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Err(Error::Protection)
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

impl PendLocator {
    pub(super) fn check_retain(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.branch().get(held)?;
        if self.storage.references().load(Ordering::Relaxed) == REFERENCE_LIMIT {
            return Err(Error::References);
        }
        Ok(())
    }

    /// Requires the same record Turn after a successful retention check.
    pub(super) fn retain(self) {
        self.storage.references().fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn release(self) {
        self.storage.references().fetch_sub(1, Ordering::Release);
    }
}

impl StorageBorrow {
    pub(super) fn retain(original: PendLocator, held: &mut TurnAccess<'_>) -> Result<Self, Error> {
        original.check_retain(held)?;
        original.retain();
        Ok(Self(original))
    }

    pub fn observe(&self) -> Result<RecordObservation, Error> {
        self.0.storage.observe(self.0.generation)
    }
}

impl Drop for StorageBorrow {
    fn drop(&mut self) {
        self.0.release();
    }
}
