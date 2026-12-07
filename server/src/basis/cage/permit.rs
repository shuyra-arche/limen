//! Revocable permission to bind a newly created Unit to one Cage generation.

use super::{CageLocator, Error};
use crate::{
    basis::pend::{
        BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, HoldingSlot, PendPool,
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};
use crate::basis::derivation::Derivation;

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

/// The BIND right grants admission into this exact namespace. A Unit's
/// resulting binding has its own lifetime, through its original Ended commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CageBind(CageLocator);

impl CageBind {
    pub(super) fn new(reference: CageLocator) -> Self {
        Self(reference)
    }
    pub fn reference(self) -> CageLocator {
        self.0
    }
}

impl CageLocator {
    /// Delegate BIND through a fresh descendant of the exact held branch.
    /// Revoking any ancestor closes subsequent delegated admissions.
    pub fn derive_bind(
        self,
        source: HoldingAccess<CageBind>,
        pool: &'static PendPool<CageBind>,
        receiver: &'static HoldingSlot<CageBind>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<CageBind>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let grant = source.resolve(held)?;
            if grant.reference() != self {
                return Err(Error::WrongAudience);
            }
            self.locked(held)?.check_open()?;
            let receiver = receiver.prepare(held)?;
            let proof = Derivation::new(held, source, grant, DeriveSeal(()));
            Ok(pool.derive(proof, receiver)?.1)
        })?
    }
}
