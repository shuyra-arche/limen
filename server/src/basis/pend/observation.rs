//! Independent permission to observe the exact local Shut of a branch.

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());

use super::{AUTHORITY_TURNS, BranchRevoker, Error, PendLocator, RegisteredUse, Registration};
use crate::basis::pend::Derivation;
use crate::basis::pend::reference::PendRef;
use crate::utils::allocator::treaty::pool::REFERENCE_LIMIT;
use crate::{
    basis::pend::{HOLDING_TURNS, HoldingAccess, HoldingSlot, PendPool, RootSupply},
    utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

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
        supply: RootSupply<ShutPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ShutPermit>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ AUTHORITY_TURNS + 3 }>::new();
        let mut pins = [const { None }; super::MAX_DEPTH + 1];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.authority.plan_chain(&mut plan)?;
        self.target.plan(&mut plan)?;
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (origin, _) = self.authority.check_ancestry(held, true)?;
            // Only the original published authority may appoint an external
            // observer. A private branch cannot found a second shared origin.
            let origin = origin.ok_or(Error::DistributionClosed)?;
            self.target.get(held)?;
            supply.issue(
                held,
                origin,
                ShutPermit(ShutBranch(self.target)),
                IssueSeal(()),
                |_, _| {},
            )
        })?
    }
}

impl HoldingAccess<ShutPermit> {
    /// Derive observation of the same condition and branch generation.
    pub fn derive_shut_observer(
        self,
        pool: &'static PendPool<ShutPermit>,
        receiver: &'static HoldingSlot<ShutPermit>,
        mode: TurnMode,
    ) -> Result<(Self, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 2 }>::new();
        let mut pins = [const { None }; super::MAX_DEPTH];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan(&mut plan)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.resolve(held)?;
            let proof = Derivation::new(held, self, permit, DeriveSeal(()), |_, _| {});
            proof.commit(pool, receiver)
        })?
    }

    pub(crate) fn shut_branch(self) -> Result<ShutBranch, Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS - 1 }>::new();
        let mut pins = [const { None }; super::MAX_DEPTH];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_authority(&mut plan)?;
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
        // Every outstanding preflight owns a pin on this exact record.
        // Leave room for all of them to publish, even if several observe
        // the same count before any one of them commits.
        if self.0.get(held)?.state.observations > usize::MAX - REFERENCE_LIMIT {
            return Err(Error::Capacity);
        }
        Ok(PreparedShutObservation(PendRef::retain(self.0, held)?))
    }
}

/// A private retention, not yet an accepted observation.
pub(crate) struct PreparedShutObservation(PendRef);

impl PreparedShutObservation {
    /// The independent grant's exact use has been published in this Turn.
    pub(crate) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        grant: RegisteredUse,
    ) -> ShutObservation {
        let branch = ShutBranch(self.0.locator());
        branch
            .0
            .get(held)
            .expect("preflighted target")
            .state
            .observations += 1;
        ShutObservation { branch, grant }
    }
}

/// A linear member of the observed branch and an independent grant use.
/// Only the original observation can return the target membership.
#[must_use]
pub(crate) struct ShutObservation {
    branch: ShutBranch,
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
            branch: self.branch,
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
        self.branch
            .0
            .get(held)
            .expect("checked target")
            .state
            .observations -= 1;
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
        if self.branch.0.get(held)?.state.observations == 0 {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}
