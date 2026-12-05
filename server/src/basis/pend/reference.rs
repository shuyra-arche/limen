//! Exact holding observations and counted storage borrows.

use core::sync::atomic::Ordering;

use crate::metal::sync::treaty::TurnPlan;
use crate::metal::{identity::treaty::Generation, sync::treaty::TurnAccess};

use super::{
    Error,
    branch::Node,
    holding::PositionRef,
    location::{PendId, PendLocator, Probe},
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
        self.pend.plan_chain(plan)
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
        self.pend.check_chain(held)?;
        self.pend.authority::<Permit>(held)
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
        for level in 0..super::branch::MAX_DEPTH {
            let probe = Probe::Grant {
                require_holding: level == 0,
            };
            match current.ancestry(probe) {
                Ok(super::branch::AncestryLocator::Derived(parent)) => current = parent,
                Ok(super::branch::AncestryLocator::Origin(origin)) => {
                    return origin.usable();
                }
                Ok(super::branch::AncestryLocator::Private) => return Ok(true),
                Err(Error::Receiver | Error::Exhausted | Error::Revoked) => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Err(Error::Protection)
    }
}

/// One actual storage contribution to the exact published Pend. An installed
/// holding owns one of these; a scoped observation can own another. Neither
/// a locator nor a receipt contributes to this account.
pub(super) enum PendRef {
    Resident(PendLocator),
    Pooled(crate::metal::memory::allocator::treaty::pool::ProjectedReference<'static, Node>),
}

/// Storage retention limited to the scope of `HoldingAccess::with_borrow`.
pub struct StorageBorrow(PendRef);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordObservation {
    pub holdings: usize,
    pub revoked: bool,
}

// The current supplier owns the implicit base retention. Match the stable
// pool's total reference limit, including that base, before moving the
// account into the actual stable allocation.
const REFERENCE_LIMIT: usize = crate::metal::memory::allocator::treaty::pool::REFERENCE_LIMIT - 1;

impl PendRef {
    /// The original supplier has just published a fresh record under its
    /// Turn. Establish its first storage contribution without a fallible
    /// retain after publication.
    pub(super) fn published_resident(original: PendLocator) -> Self {
        let references = original
            .resident_storage()
            .expect("resident reference")
            .references();
        assert_eq!(references.fetch_add(1, Ordering::Relaxed), 0);
        Self::Resident(original)
    }

    pub(super) fn locator(&self) -> PendLocator {
        match self {
            Self::Resident(original) => *original,
            Self::Pooled(original) => original.get().locator,
        }
    }

    /// New contributions are admitted under the exact record Turn. Returning
    /// an existing contribution requires no new capacity or other Turn.
    pub(super) fn retain(original: PendLocator, held: &mut TurnAccess<'_>) -> Result<Self, Error> {
        original.retain(held)
    }

    pub(super) fn retain_resident(original: PendLocator) -> Result<Self, Error> {
        let references = original
            .resident_storage()
            .expect("resident reference")
            .references();
        if references.load(Ordering::Relaxed) >= REFERENCE_LIMIT {
            return Err(Error::References);
        }
        references.fetch_add(1, Ordering::Relaxed);
        Ok(Self::Resident(original))
    }
}

impl Drop for PendRef {
    fn drop(&mut self) {
        if let Self::Resident(original) = self {
            original
                .resident_storage()
                .expect("resident reference")
                .references()
                .fetch_sub(1, Ordering::Release);
        }
    }
}

impl StorageBorrow {
    pub(super) fn retain(original: PendLocator, held: &mut TurnAccess<'_>) -> Result<Self, Error> {
        Ok(Self(PendRef::retain(original, held)?))
    }

    pub fn observe(&self) -> Result<RecordObservation, Error> {
        match &self.0 {
            PendRef::Resident(original) => original
                .resident_storage()
                .expect("resident reference")
                .observe_resident(original.sequence()),
            PendRef::Pooled(original) => original.get().observe(),
        }
    }
}
