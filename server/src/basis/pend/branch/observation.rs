//! Independent permission to observe the exact local Shut of a branch.

use super::{BranchRevoker, CHAIN_TURNS, Error, PendLocator, RegisteredUse, Registration};
use crate::basis::pend::reference::PendRef;
use crate::{
    basis::pend::{DirectSlot, HOLDING_TURNS, HoldingAccess},
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

/// Observation authority for one exact Pend branch generation.
#[derive(Clone, Copy)]
pub struct ShutPermit(ShutBranch);

impl ShutPermit {
    pub(crate) fn branch(self) -> ShutBranch {
        self.0
    }
}

/// The exact source captured from a ShutPermit. All later admission and
/// service revalidate it under the original branch Turn.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ShutBranch(PendLocator);

impl BranchRevoker {
    /// Found an observation grant in an independent branch. Its authority
    /// can survive the observed branch's own closure, or be revoked separately.
    pub fn issue_shut_observer(
        &self,
        receiver: &'static DirectSlot<ShutPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ShutPermit>, BranchRevoker), Error> {
        if self
            .target
            .resident_storage()
            .is_some_and(|storage| core::ptr::addr_eq(storage, receiver))
        {
            return Err(Error::Receiver);
        }
        let mut workspace = TurnWorkspace::<{ CHAIN_TURNS + 3 }>::new();
        let mut pins = [const { None }; super::MAX_DEPTH + 1];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.authority.plan_chain(&mut plan)?;
        self.target.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            if receiver.supplies(held, self.target)? {
                return Err(Error::Receiver);
            }
            let (origin, _) = self.authority.check_ancestry(held, true)?;
            self.target.get(held)?;
            let permit = ShutPermit(ShutBranch(self.target));
            match origin {
                Some(origin) => origin.issue(held, receiver, permit),
                None => receiver.publish(held, permit),
            }
        })?
    }
}

impl HoldingAccess<ShutPermit> {
    /// Derive observation of the same condition and branch generation.
    pub fn derive_shut_observer(
        self,
        receiver: &'static DirectSlot<ShutPermit>,
        mode: TurnMode,
    ) -> Result<(Self, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 2 }>::new();
        let mut pins = [const { None }; super::MAX_DEPTH];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.resolve(held)?;
            receiver.derive(held, self, permit)
        })?
    }

    pub(crate) fn shut_branch(self) -> Result<ShutBranch, Error> {
        let mut workspace = TurnWorkspace::<HOLDING_TURNS>::new();
        let mut pins = [const { None }; super::MAX_DEPTH];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| Ok(self.resolve(held)?.branch()))?
    }
}

impl ShutBranch {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.plan(plan)
    }

    pub(crate) fn is_shut(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        // Ancestor closure blocks new uses. This predicate observes the
        // target's own irreversible transition, including sweep handoff.
        Ok(self.0.get(held)?.check_open() == Err(Error::Revoked))
    }

    /// Retain the exact observed branch before Arm can publish its use.
    /// The preparation owns the reference, including on rollback.
    pub(crate) fn prepare_registration(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedShutObservation, Error> {
        Ok(PreparedShutObservation(PendRef::retain(self.0, held)?))
    }
}

/// A private retention, not yet an accepted observation.
pub(crate) struct PreparedShutObservation(PendRef);

impl PreparedShutObservation {
    /// The independent grant's exact use has been published in this Turn.
    pub(crate) fn publish(self, grant: RegisteredUse) -> ShutObservation {
        ShutObservation {
            reference: self.0,
            grant,
        }
    }
}

/// One accepted use and its actual retention of the observed generation.
/// Only the original registration can return this contribution.
pub(crate) struct ShutObservation {
    reference: PendRef,
    grant: RegisteredUse,
}

/// Discovery and exact comparison of an accepted observation, without an
/// additional retention or the right to settle it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ShutObservationLocator {
    branch: ShutBranch,
    grant: Registration,
}

impl ShutObservation {
    pub(crate) fn locator(&self) -> ShutObservationLocator {
        ShutObservationLocator {
            branch: ShutBranch(self.reference.locator()),
            grant: self.grant.locator(),
        }
    }

    /// The original route and grant were revalidated in the same Turn.
    pub(crate) fn retire(self, held: &mut TurnAccess<'_>) {
        self.locator()
            .check(held)
            .expect("original Shut observation");
        self.grant
            .locator()
            .unregister(held)
            .expect("original observation use");
        // The retained target is released only after its exact use settles.
    }
}

impl ShutObservationLocator {
    pub(crate) fn branch(self) -> ShutBranch {
        self.branch
    }

    pub(crate) fn grant(self) -> Registration {
        self.grant
    }

    pub(crate) fn check(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if !self.grant.registered(held)? {
            return Err(Error::Receiver);
        }
        self.branch.0.get(held)?;
        Ok(())
    }
}
