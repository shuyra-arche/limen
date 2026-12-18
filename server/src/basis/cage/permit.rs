//! Revocable permission to bind a newly created Unit to one Cage generation.

use super::{CageId, CageLocator, Error};
use crate::basis::pend::Derivation;
use crate::{
    basis::pend::{
        BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, HoldingSlot, PendPool,
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

impl CageLocator {
    /// Delegate BIND through a fresh descendant of the exact held branch.
    /// Revoking any ancestor closes subsequent delegated admissions.
    pub fn derive_bind(
        self,
        source: HoldingAccess<CageId>,
        pool: &'static PendPool<CageId>,
        receiver: &'static HoldingSlot<CageId>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<CageId>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let grant = source.resolve(held)?;
            if grant != self.id() {
                return Err(Error::WrongAudience);
            }
            self.locked(held)?.check_open()?;
            let proof = Derivation::new(held, source, grant, DeriveSeal(()), |_, _| {});
            Ok(proof.commit(pool, receiver)?)
        })?
    }
}
