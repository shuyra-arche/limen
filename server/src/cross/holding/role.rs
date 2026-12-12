//! Join the actual source binding, role owner and reserved destination.

use super::{CAGE_HOLDING_TURNS, HoldingSource, SourceError};
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive, Published},
        pend::{
            BranchRevoker, DeliveryMode, HOLDING_PINS, PendPool,
            role::{Class, Limit, RolePermit, Target},
        },
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

pub enum Action {
    Share,
    Transfer,
    Derive {
        limit: Limit,
        records: &'static PendPool<RolePermit>,
    },
}

/// The owner supplies its own target and required class. A receiver and
/// numeric role description alone never select a resource. Only Derive
/// produces a new revoker, returned to the delegator on successful delivery.
pub fn deliver<'a>(
    target: &Published<Target>,
    expected: Class,
    source: impl Into<HoldingSource<'a, RolePermit>>,
    receiver: &CageOwner,
    receive: LocalReceive,
    action: Action,
    mode: TurnMode,
) -> Result<(LocalHandle, Option<BranchRevoker>), SourceError> {
    let destination = receiver.delivery(receive)?;
    let source = source.into().discover()?;
    // Target custody, receiving Cage and optional child record pool.
    let mut workspace = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 3 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    target.plan_role(&mut plan);
    source.plan(&mut plan)?;
    destination.plan(&mut plan);
    if let Action::Derive { records, .. } = &action {
        records.plan_publication(&mut plan);
    }
    plan.acquire(mode, |held| {
        let original = source.holding(held)?;
        let delivery = match action {
            Action::Share => DeliveryMode::Share,
            Action::Transfer => DeliveryMode::Transfer,
            Action::Derive { limit, records } => {
                let (handle, revoker) = target.derive_role_held(
                    held,
                    original,
                    expected,
                    destination,
                    limit,
                    records,
                )?;
                return Ok((handle, Some(revoker)));
            }
        };
        let handle = target.deliver_role_held(held, original, expected, destination, delivery)?;
        Ok((handle, None))
    })?
}

#[cfg(test)]
#[path = "../../../tests/cross/holding/role.rs"]
mod tests;
