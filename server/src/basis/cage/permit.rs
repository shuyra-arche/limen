//! Revocable permission to bind a newly created Unit to one Cage generation.

use super::{CageRef, Error};
use crate::{
    basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess},
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

/// The BIND right grants admission into this exact namespace. A Unit's
/// resulting binding has its own lifetime, through its original Ended commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CageBind(CageRef);

impl CageBind {
    pub(super) fn new(reference: CageRef) -> Self {
        Self(reference)
    }
    pub fn reference(self) -> CageRef {
        self.0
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
        let mut pins = [const { None }; HOLDING_TURNS];
        let mut plan = workspace.plan_with_pins(&mut pins);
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
