//! Execution-bound admission and delivery for Flat maintenance.

use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        cell::{MaintenanceId, MaintenanceMode, MaintenanceRequest, MaintenanceRequestId},
        flat::{self, Flat, FlatIssuer, FlatPermit, HeldAt, PAIR_MAINTENANCE_TURNS},
        pend::{DeliveryMode, HOLDING_TURNS, HoldingAccess, HoldingLocator},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

use super::{CageSource, Error, HoldingSource};

impl CageSource<'_> {
    pub fn prepare_flat_maintenance(
        self,
        handle: LocalHandle,
        flat: &Flat,
        expected: HeldAt,
        maintenance: MaintenanceMode,
        successor: HoldingLocator<FlatPermit>,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<MaintenanceRequestId, Error> {
        let source = HoldingSource::from((self, handle)).discover()?;
        let original = flat.prepare_holding(expected)?;
        let mut work = TurnWorkspace::<{ PAIR_MAINTENANCE_TURNS + 2 }>::new();
        let mut plan = work.plan();
        original.plan(&mut plan);
        source.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        request.plan(&mut plan);
        plan.acquire(mode, |held| {
            let current = source.holding(held)?;
            Ok(original.offer_maintenance_held(held, maintenance, current, successor, request)?)
        })?
    }

    pub fn begin_flat_maintenance(
        self,
        handle: LocalHandle,
        flat: &Flat,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        mode: TurnMode,
    ) -> Result<MaintenanceId, Error> {
        let successor = ticket.successor().map_err(flat::Error::Cell)?;
        let source = HoldingSource::from((self, handle)).discover()?;
        let original = flat.prepare_holding(expected)?;
        let mut work = TurnWorkspace::<{ PAIR_MAINTENANCE_TURNS + 2 }>::new();
        let mut plan = work.plan();
        original.plan(&mut plan);
        source.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        ticket.plan(&mut plan);
        plan.acquire(mode, |held| {
            let current = source.holding(held)?;
            Ok(original.begin_maintenance_held(held, ticket, current, successor)?)
        })?
    }
}

impl FlatIssuer {
    pub fn share_maintenance_to_cage(
        &self,
        flat: &Flat,
        source: HoldingAccess<FlatPermit>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive)?;
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS + 1 }>::new();
        let mut plan = work.plan();
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan(&mut plan)?;
        delivery.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check_maintenance_delivery(flat, held, source)?;
            Ok(delivery.deliver(held, source, DeliveryMode::Share)?)
        })?
    }
}
