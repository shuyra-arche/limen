//! Execution-bound admission and delivery for Flat maintenance.

use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        cell::{MaintenanceId, MaintenanceMode, MaintenanceRequest, MaintenanceRequestId},
        flat::{self, Flat, FlatIssuer, FlatPermit, HeldAt, PAIR_MAINTENANCE_TURNS},
        pend::{DeliveryMode, HoldingLocator},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

use super::{CAGE_HOLDING_TURNS, CageSource, Error, HoldingSource};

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

pub fn share_maintenance_to_cage<'a>(
    issuer: &FlatIssuer,
    flat: &Flat,
    source: impl Into<HoldingSource<'a, FlatPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    let delivery = owner.delivery(receive)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS + 1 }>::new();
    let mut plan = work.plan();
    issuer.plan_maintenance_delivery(flat, &mut plan);
    source.plan(&mut plan)?;
    delivery.plan(&mut plan);
    plan.acquire(mode, |held| {
        let source = source.holding(held)?;
        issuer.check_maintenance_delivery(flat, held, source)?;
        Ok(delivery.deliver(held, source, DeliveryMode::Share)?)
    })?
}
