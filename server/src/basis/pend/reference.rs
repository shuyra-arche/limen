//! Exact holding observations and counted storage borrows.

use crate::utils::sync::treaty::TurnAccess;
use crate::utils::sync::treaty::TurnPlan;

use super::{
    Error,
    dependency::Node,
    holding::{HoldingOwner, Position},
    location::{PendId, PendLocator, Probe},
};

/// An observation can identify the original installation but cannot act on it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Observe {}

/// Copying this access never creates a storage or holding contribution.
pub struct HoldingAccess<Permit: 'static, Role = ()> {
    pub(super) owner: &'static dyn HoldingOwner,
    pub(super) slot: Position,
    pub(super) pend: PendLocator,
    pub(super) permit: core::marker::PhantomData<fn() -> (Permit, Role)>,
}

impl<Permit, Role> Clone for HoldingAccess<Permit, Role> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit, Role> Copy for HoldingAccess<Permit, Role> {}

impl<Permit, Role> PartialEq for HoldingAccess<Permit, Role> {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::addr_eq(self.owner, other.owner)
            && self.slot == other.slot
            && self.pend == other.pend
    }
}

impl<Permit, Role> Eq for HoldingAccess<Permit, Role> {}

/// Exact installed holding identity, with no projection back to authority.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::basis) struct HoldingIdentity {
    namespace: usize,
    slot: Position,
    pend: PendId,
}

impl Eq for HoldingIdentity {}

impl<Permit: Copy, Role> HoldingAccess<Permit, Role> {
    pub(in crate::basis) fn identity(self) -> HoldingIdentity {
        HoldingIdentity {
            namespace: core::ptr::from_ref(self.owner).addr(),
            slot: self.slot,
            pend: self.pend.id(),
        }
    }

    /// One child link and one independent use may draw from the same
    /// edge pool in a joint Turn. Both individual checks would see one free slot.
    pub(crate) fn check_joint_edges(
        self,
        held: &mut TurnAccess<'_>,
        other: Self,
    ) -> Result<(), Error> {
        if core::ptr::eq(self.pend.edge_pool(), other.pend.edge_pool()) {
            self.pend.check_edge_supply(held, 2)?;
        }
        Ok(())
    }
    pub fn pend_id(self) -> PendId {
        self.pend.id()
    }

    /// Plan the complete authority and the original edge supply for a
    /// possible derivation or use registration.
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.pend.plan_edges(plan);
        self.plan_authority(plan)
    }

    /// Join only the exact holding position, branch chain and publishing Root.
    pub(crate) fn plan_authority(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.owner.plan(plan);
        self.pend.plan_chain(plan)
    }

    pub(super) fn check_holding(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let installed = self.owner.reference(self.slot, held)?.locator();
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
        Self(holding.pend, core::marker::PhantomData)
    }

    pub(crate) fn id(self) -> super::PendId {
        self.0.id()
    }

    /// Exhaustion, revocation and reclamation of this exact record are
    /// irreversible. A transfer preserves the ledger's holding count.
    pub(crate) fn retains(self) -> Result<bool, Error> {
        self.0.retains_grant()
    }
}

impl PendLocator {
    pub(super) fn retains_grant(self) -> Result<bool, Error> {
        // Reclamation only needs one irreversible reason for withdrawal. A
        // snapshot that races later closure conservatively leaves the grant for
        // the next inspection. No operation is authorized by these samples.
        let mut current = self;
        for level in 0..super::branch::MAX_DEPTH {
            let probe = Probe::Grant {
                require_holding: level == 0,
            };
            match current.ancestry(probe) {
                Ok(super::Source::Derived(parent)) => current = parent,
                Ok(super::Source::Origin(origin)) => {
                    return origin.usable();
                }
                Ok(super::Source::Private) => return Ok(true),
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
pub(in crate::basis) struct PendRef<Role = ()>(
    pub(super) crate::utils::allocator::treaty::pool::ProjectedReference<'static, Node>,
    core::marker::PhantomData<fn() -> Role>,
);

/// Storage retention limited to the scope of `HoldingAccess::with_borrow`.
pub struct StorageBorrow(PendRef);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordObservation {
    pub holdings: usize,
    pub revoked: bool,
}

impl<Role> PendRef<Role> {
    pub(in crate::basis) fn locator(&self) -> PendLocator {
        self.0.get().locator
    }
}

impl PendRef {
    pub(super) fn new(
        reference: crate::utils::allocator::treaty::pool::ProjectedReference<'static, Node>,
    ) -> Self {
        Self(reference, core::marker::PhantomData)
    }

    /// Publication or Share has already credited this installation. Retag
    /// the existing contribution without taking a second storage reference.
    pub(super) fn into_holding(self) -> PendRef<super::HoldingPosition> {
        PendRef(self.0, core::marker::PhantomData)
    }

    /// New contributions are admitted under the exact Node Turn.
    pub(super) fn retain(original: PendLocator, held: &mut TurnAccess<'_>) -> Result<Self, Error> {
        original.retain(held)
    }
}

impl StorageBorrow {
    pub(super) fn retain(original: PendLocator, held: &mut TurnAccess<'_>) -> Result<Self, Error> {
        Ok(Self(PendRef::retain(original, held)?))
    }

    pub fn observe(&self) -> Result<RecordObservation, Error> {
        self.0.0.get().observe()
    }
}
