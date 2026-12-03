//! Revocable permission to bind a newly created Unit to one Cage generation.

use super::{CageOwner, CageRef, Error};
use crate::{
    basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess},
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

/// The BIND right grants admission into this exact namespace. A Unit's
/// resulting binding has its own lifetime, through its original Ended commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CageBind(CageRef);

impl CageBind {
    pub fn reference(self) -> CageRef {
        self.0
    }
}

impl CageOwner {
    /// Issue an independently revocable BIND root while the original Cage
    /// accepts new bindings. The owner retains its separate closure duty.
    pub fn issue_bind(
        &self,
        receiver: &'static DirectSlot<CageBind>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<CageBind>, BranchRevoker), Error> {
        let reference = self.reference();
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        reference.plan(&mut plan);
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            reference.locked(held)?.check_open()?;
            Ok(receiver.publish(held, CageBind(reference))?)
        })?
    }
}

impl CageRef {
    /// Delegate BIND through a fresh descendant of the exact held branch.
    /// Revoking any ancestor closes subsequent delegated admissions.
    pub fn derive_bind(
        self,
        source: HoldingAccess<CageBind>,
        receiver: &'static DirectSlot<CageBind>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<CageBind>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let grant = source.resolve(held)?;
            if grant.reference() != self {
                return Err(Error::WrongAudience);
            }
            self.locked(held)?.check_open()?;
            Ok(receiver.derive(held, source, grant)?)
        })?
    }
}
