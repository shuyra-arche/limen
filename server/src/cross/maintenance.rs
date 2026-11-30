//! Joint Cage authorization and Flat maintenance admission.

use crate::{
    basis::{
        cage::{self, CageOwner, LocalHandle, LocalReceive},
        cell::{MaintenanceId, MaintenanceMode},
        flat::{
            self, Flat, FlatIssuer, FlatPermit, HeldAt, MaintenanceRequest, MaintenanceRequestId,
            PAIR_MAINTENANCE_TURNS,
        },
        pend::{self, DeliveryMode, HoldingLocator},
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

use super::{
    HoldingSource,
    execution::{self, CageSource},
    holding::CAGE_HOLDING_TURNS,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Source(execution::Error),
    Cage(cage::Error),
    Flat(flat::Error),
    Pend(pend::Error),
    Acquire(TurnAcquireError),
}

impl From<execution::Error> for Error {
    fn from(error: execution::Error) -> Self {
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
    source: (CageSource<'_>, LocalHandle),
    flat: &Flat,
    expected: HeldAt,
    ticket: MaintenanceRequestId,
    mode: TurnMode,
) -> Result<MaintenanceId, Error> {
    let successor = flat::maintenance_successor(ticket).map_err(flat::Error::Cell)?;
    let source = HoldingSource::from(source).discover()?;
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
