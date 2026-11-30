//! Actual local-space delivery and admission for Flat maintenance.

use crate::basis::pend::{LocalHandle, LocalReceive, SpaceOwner, SpaceSource};

use super::*;

impl FlatIssuer {
    pub fn share_maintenance_to_space(
        &self,
        flat: &Flat,
        source: RootHolding<FlatPermit>,
        owner: &SpaceOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive)?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&flat.slot.state).expect("original Flat issuer");
        source.plan(&mut plan);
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
            delivery.check(held)?;
            let installed = source.deliver(held, delivery.receiver(), false)?;
            Ok(delivery.publish(held, installed))
        })?
    }
}

impl Flat {
    /// Prepare the original maintenance request using one exact local holding.
    pub fn prepare_maintenance_in_space(
        &self,
        expected: HeldAt,
        maintenance: MaintenanceMode,
        source: (SpaceSource<'_>, LocalHandle),
        successor: RootRef<FlatPermit>,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<MaintenanceRequestId, Error> {
        let (space, handle) = source;
        let current = space.holding(handle)?;
        self.with_holding_plan::<{ 5 + 3 }, _>(
            expected,
            mode,
            |plan| {
                space.plan(plan);
                current.plan(plan);
                successor.plan(plan);
                request.plan(plan);
            },
            |held, cell| {
                space.check_holding(held, handle, current)?;
                self.check_right(
                    held,
                    expected,
                    current.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
                self.check_right(held, expected, successor, FlatRight::Maintain, true)?;
                Ok(request.offer(held, expected, cell.id(), maintenance, current, successor)?)
            },
        )
    }

    /// Jointly verify the original local slot, branch and independent
    /// pre-accepted successor before the Cell takes over the drain.
    pub fn begin_maintenance_in_space(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        source: (SpaceSource<'_>, LocalHandle),
        mode: TurnMode,
    ) -> Result<MaintenanceId, Error> {
        let (space, handle) = source;
        let current = space.holding(handle)?;
        let successor = ticket.successor()?;
        self.with_holding_plan::<{ 5 + 3 }, _>(
            expected,
            mode,
            |plan| {
                space.plan(plan);
                current.plan(plan);
                successor.plan(plan);
                ticket.plan(plan);
            },
            |held, cell| {
                space.check_holding(held, handle, current)?;
                self.check_right(
                    held,
                    expected,
                    current.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
                self.check_right(held, expected, successor, FlatRight::Maintain, true)?;
                Ok(cell.begin_maintenance(held, expected, ticket, current)?)
            },
        )
    }
}
