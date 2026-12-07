//! Joint Cage authorization and Flat maintenance admission.

use crate::{
    basis::{
        cage::{self, CageOwner, LocalHandle, LocalReceive},
        cell::{MaintenanceId, MaintenanceMode},
        flat::{
            self, Flat, FlatIssuer, FlatPermit, HeldAt, MaintenanceRequest, MaintenanceRequestId,
            PAIR_MAINTENANCE_TURNS,
        },
        pend::{self, DeliveryMode, HOLDING_PINS, HoldingLocator},
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

use super::{
    HoldingSource,
    holding::CAGE_AUTHORITY_TURNS,
    holding::{CageSource, SourceError},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Source(SourceError),
    Cage(cage::Error),
    Flat(flat::Error),
    Pend(pend::Error),
    Acquire(TurnAcquireError),
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<flat::Error> for Error {
    fn from(error: flat::Error) -> Self {
        Self::Flat(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

pub fn prepare_flat_maintenance(
    source: (CageSource<'_>, LocalHandle),
    flat: &Flat,
    expected: HeldAt,
    maintenance: MaintenanceMode,
    successor: HoldingLocator<FlatPermit>,
    request: &'static MaintenanceRequest,
    mode: TurnMode,
) -> Result<MaintenanceRequestId, Error> {
    let source = HoldingSource::from(source).discover()?;
    let original = flat.prepare_holding(expected)?;
    let mut work = TurnWorkspace::<{ PAIR_MAINTENANCE_TURNS + 2 }>::new();
    let mut pins = [const { None }; 2 * HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan(&mut plan);
    source.plan(&mut plan)?;
    successor.plan(&mut plan)?;
    request.plan(&mut plan);
    plan.acquire(mode, |held| {
        let current = source.holding(held)?;
        Ok(flat.offer_maintenance_held(original, held, maintenance, current, successor, request)?)
    })?
}

pub fn begin_flat_maintenance(
    source: (CageSource<'_>, LocalHandle),
    flat: &Flat,
    expected: HeldAt,
    ticket: MaintenanceRequestId,
    mode: TurnMode,
) -> Result<MaintenanceId, Error> {
    let successor = flat::maintenance_successor(ticket)?;
    let source = HoldingSource::from(source).discover()?;
    let original = flat.prepare_holding(expected)?;
    let mut work = TurnWorkspace::<{ PAIR_MAINTENANCE_TURNS + 2 }>::new();
    let mut pins = [const { None }; 2 * HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan(&mut plan);
    source.plan(&mut plan)?;
    successor.plan(&mut plan)?;
    ticket.plan(&mut plan);
    plan.acquire(mode, |held| {
        let current = source.holding(held)?;
        Ok(flat.begin_maintenance_held(original, held, ticket, current, successor)?)
    })?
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
    let mut work = TurnWorkspace::<{ 1 + CAGE_AUTHORITY_TURNS + 1 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    issuer.plan_maintenance_delivery(flat, &mut plan);
    source.plan_authority(&mut plan)?;
    delivery.plan(&mut plan);
    plan.acquire(mode, |held| {
        let source = source.holding(held)?;
        issuer.check_maintenance_delivery(flat, held, source)?;
        Ok(delivery.deliver(held, source, DeliveryMode::Share)?)
    })?
}

#[cfg(test)]
#[path = "../../tests/basis/flat/cage_maintenance.rs"]
mod tests;
