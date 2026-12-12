//! Bounded Recall Identify under the same protection as both original
//! authorities and the provider's exact resident Route.

use super::Refusal;
use limen_treaty::routing::Identify;

use crate::{
    basis::{
        cage,
        pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
    },
    cross::{
        continuation::{Current, Error as CurrentError},
        holding::{Admission, HoldingSource, SourceError},
    },
    units::request::{self, Grant, RouteId, RouteRef},
    utils::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

pub(super) enum Error {
    Current(CurrentError),
    Source(SourceError),
    Pend(pend::Error),
    Route(request::Error),
    Busy,
    Denied,
}

impl From<CurrentError> for Error {
    fn from(value: CurrentError) -> Self {
        Self::Current(value)
    }
}
impl From<SourceError> for Error {
    fn from(value: SourceError) -> Self {
        Self::Source(value)
    }
}
impl From<pend::Error> for Error {
    fn from(value: pend::Error) -> Self {
        Self::Pend(value)
    }
}
impl From<request::Error> for Error {
    fn from(value: request::Error) -> Self {
        Self::Route(value)
    }
}
impl From<TurnAcquireError> for Error {
    fn from(_: TurnAcquireError) -> Self {
        Self::Busy
    }
}

impl Error {
    pub(super) fn refusal(self) -> Refusal {
        match self {
            Self::Route(request::Error::Unsupported) => Refusal::Unsupported,
            Self::Busy
            | Self::Current(CurrentError::Acquire(_))
            | Self::Source(SourceError::Acquire(_))
            | Self::Pend(pend::Error::Acquire(_))
            | Self::Route(request::Error::Acquire(_)) => Refusal::Busy,
            Self::Current(CurrentError::Gone)
            | Self::Source(SourceError::Cage(
                cage::Error::StaleHandle | cage::Error::StaleBinding | cage::Error::Gone,
            ))
            | Self::Route(request::Error::Cage(cage::Error::Gone))
            | Self::Pend(pend::Error::Exhausted) => Refusal::Stale,
            _ => Refusal::Denied,
        }
    }
}

pub(super) fn discover_route(route: &Admission<Grant>) -> Result<RouteRef, Error> {
    let mut workspace = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 2 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    route.plan_authority(&mut plan)?;
    plan.acquire(TurnMode::Slow, |held| {
        Ok(route.holding(held)?.resolve(held)?.request_route()?)
    })?
}

#[inline(never)]
fn identify(current: &Current, request: Identify) -> Result<RouteId, Error> {
    let occupancy = current.occupancy()?;
    let cage = current.cage_source()?.ok_or(Error::Denied)?;
    let route = HoldingSource::from((cage, cage.resolve_wire(request.route)?)).discover()?;
    let receipt =
        HoldingSource::<Grant>::from((cage, cage.resolve_wire(request.receipt)?)).discover()?;
    let original = discover_route(&route)?;

    // Two bounded chains, the shared Cage and Unit, the current Room and
    // the exact provider record. Duplicate physical locks are counted once.
    let mut workspace = TurnWorkspace::<{ 2 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
    let mut pins = [const { None }; 2 * HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    route.plan_authority(&mut plan)?;
    receipt.plan_authority(&mut plan)?;
    original.plan(&mut plan);
    plan.include(&current.room.state);
    plan.acquire(TurnMode::Slow, |held| {
        held.access(&current.room.state)
            .ok_or(Error::Denied)?
            .check_continuing(occupancy)
            .map_err(CurrentError::from)?;
        let checked = route.holding(held)?.resolve(held)?.request_route()?;
        if checked != original {
            return Err(Error::Denied);
        }
        let receipt = receipt.holding(held)?.resolve(held)?;
        Ok(checked.identify(
            held,
            receipt,
            occupancy.unit().binding(),
            request::ReceiptRights::for_identify(request.required_mask).ok_or(Error::Denied)?,
            request.inspect,
        )?)
    })?
}

pub(super) fn reply(current: &Current, request: Identify) -> [u64; 3] {
    match identify(current, request) {
        Ok(id) => {
            let [low, high] = id.words();
            [0, low, high]
        }
        Err(error) => error.refusal().words(),
    }
}
