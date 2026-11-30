//! Actual local-space delivery and admission for Flat maintenance.

use crate::basis::{
    cage::{CageOwner, LocalHandle, LocalReceive},
    pend::DeliveryMode,
};

use super::*;

impl FlatIssuer {
    pub fn share_maintenance_to_cage(
        &self,
        flat: &Flat,
        source: RootHolding<FlatPermit>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive)?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&flat.slot.state).expect("original Flat issuer");
        source.plan(&mut plan)?;
        delivery.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = flat.locked(held)?;
            state.check_open()?;
            state.check_ordinary()?;
            let permit = source.resolve(held)?;
            if self.flat != flat.id || permit.flat != flat.id || permit.right != FlatRight::Maintain
            {
                return Err(Error::Scope);
            }
            Ok(delivery.deliver(held, source, DeliveryMode::Share)?)
        })?
    }
}
