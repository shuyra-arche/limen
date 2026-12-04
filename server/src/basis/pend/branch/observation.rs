//! Independent permission to observe the exact local Shut of a branch.

use super::{BranchLocator, BranchRevoker, CHAIN_TURNS, Error, Registration};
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
pub(crate) struct ShutBranch(BranchLocator);

impl BranchRevoker {
    /// Found an observation grant in an independent branch. Its authority
    /// can survive the observed branch's own closure, or be revoked separately.
    pub fn issue_shut_observer(
        &self,
        receiver: &'static DirectSlot<ShutPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ShutPermit>, BranchRevoker), Error> {
        if core::ptr::addr_eq(self.target.0.storage, receiver) {
            return Err(Error::Receiver);
        }
        let mut workspace = TurnWorkspace::<{ CHAIN_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        self.authority.plan_chain(&mut plan)?;
        self.target.plan(&mut plan);
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let origin = self.authority.check_ancestry(held, true)?;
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
        let mut plan = workspace.plan();
        self.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.resolve(held)?;
            receiver.derive(held, self, permit)
        })?
    }

    pub(crate) fn shut_branch(self) -> Result<ShutBranch, Error> {
        let mut workspace = TurnWorkspace::<HOLDING_TURNS>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| Ok(self.resolve(held)?.branch()))?
    }
}

impl ShutBranch {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.plan(plan);
    }

    pub(crate) fn is_shut(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        // Ancestor closure blocks new uses. This predicate observes the
        // target's own irreversible transition, including sweep handoff.
        Ok(self.0.get(held)?.check_open() == Err(Error::Revoked))
    }

    pub(crate) fn check_registration(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.0.check_retain(held)
    }

    /// The caller checked this retention in the same joint Arm Turn and
    /// published the independent grant's exact Tock use.
    pub(crate) fn register(
        self,
        held: &mut TurnAccess<'_>,
        grant: Registration,
    ) -> ShutObservation {
        self.check_registration(held)
            .expect("preflighted branch retention");
        self.0.0.retain();
        ShutObservation {
            branch: self,
            grant,
        }
    }
}

/// One accepted use on the observer's authorization branch and one
/// retention of the observed generation. The target's sweep can finish
/// independently while its storage remains retained by this observation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ShutObservation {
    branch: ShutBranch,
    grant: Registration,
}

impl ShutObservation {
    pub(crate) fn grant(self) -> Registration {
        self.grant
    }

    pub(crate) fn check(self, held: &mut TurnAccess<'_>, branch: ShutBranch) -> Result<(), Error> {
        if branch != self.branch || !self.grant.registered(held)? {
            return Err(Error::Receiver);
        }
        self.branch.0.get(held)?;
        Ok(())
    }

    pub(crate) fn retire(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.branch.0.get(held)?;
        self.grant.unregister(held)?;
        self.branch.0.0.release();
        Ok(())
    }
}
