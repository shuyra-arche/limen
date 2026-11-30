//! Joint Nest reservation, typed holding and Cage delivery.

use crate::{
    basis::{
        cage::{self, CageOwner, Delivery, LocalHandle, LocalReceive},
        execution::{self, CageSource},
        nest::{self, LocalNest, NestIssuer, NestReserve, SpanId},
        pend::{self, BranchRevoker, DeliveryMode, HOLDING_TURNS, HoldingAccess, RecordSlot},
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};
use limen_treaty::model::InternalRange;

use super::{
    HoldingSource,
    holding::{Admission, CAGE_HOLDING_TURNS},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Source(execution::Error),
    Cage(cage::Error),
    Nest(nest::Error),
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

impl From<nest::Error> for Error {
    fn from(error: nest::Error) -> Self {
        Self::Nest(error)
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

pub fn share_reserve_to_cage<'a>(
    issuer: &NestIssuer,
    source: impl Into<HoldingSource<'a, NestReserve>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    ReserveDelivery::prepare(issuer, source, owner, receive)?.share(mode)
}

pub fn transfer_reserve_to_cage<'a>(
    issuer: &NestIssuer,
    source: impl Into<HoldingSource<'a, NestReserve>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    ReserveDelivery::prepare(issuer, source, owner, receive)?.transfer(mode)
}

/// An exact source and destination discovered for reservation delivery.
/// It may outlive the current dispatch. Commit rechecks both positions,
/// the exact live Unit and binding, and the Nest's native admission.
pub struct ReserveDelivery<'issuer> {
    issuer: &'issuer NestIssuer,
    source: Admission<NestReserve>,
    destination: Delivery,
}

impl<'issuer> ReserveDelivery<'issuer> {
    pub fn prepare<'source>(
        issuer: &'issuer NestIssuer,
        source: impl Into<HoldingSource<'source, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
    ) -> Result<Self, Error> {
        let destination = owner.delivery(receive)?;
        let source = source.into().discover()?;
        Ok(Self {
            issuer,
            source,
            destination,
        })
    }

    pub fn share(self, mode: TurnMode) -> Result<LocalHandle, Error> {
        self.commit(DeliveryMode::Share, mode)
    }

    pub fn transfer(self, mode: TurnMode) -> Result<LocalHandle, Error> {
        self.commit(DeliveryMode::Transfer, mode)
    }

    fn commit(self, delivery_mode: DeliveryMode, mode: TurnMode) -> Result<LocalHandle, Error> {
        let mut workspace = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS + 1 }>::new();
        let mut plan = workspace.plan();
        self.issuer.plan_reserve_issuer(&mut plan);
        self.source.plan(&mut plan)?;
        self.destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            let source = self.source.holding(held)?;
            self.issuer.check_reserve_delivery(held, source)?;
            Ok(self.destination.deliver(held, source, delivery_mode)?)
        })?
    }
}

/// Jointly publish a narrowed child in separately supplied record storage
/// and install its first holding in the exact internal receiving slot.
pub fn derive_reserve_to_cage(
    issuer: &NestIssuer,
    source: HoldingAccess<NestReserve>,
    storage: &'static RecordSlot<NestReserve>,
    owner: &CageOwner,
    receive: LocalReceive,
    window: InternalRange,
    mode: TurnMode,
) -> Result<(LocalHandle, BranchRevoker), Error> {
    nest::check_span_alignment(window)?;
    let delivery = owner.delivery(receive)?;
    let mut workspace = TurnWorkspace::<{ 1 + HOLDING_TURNS + 1 + 2 }>::new();
    let mut plan = workspace.plan();
    issuer.plan_reserve_issuer(&mut plan);
    source.plan(&mut plan)?;
    delivery.plan(&mut plan);
    storage.plan_publication(&mut plan);
    plan.acquire(mode, |held| {
        let narrowed = issuer.check_reserve_derivation(held, source, window)?;
        Ok(delivery.derive(held, source, storage, narrowed)?)
    })?
}

pub fn reserve_nest_span(
    source: (CageSource<'_>, LocalHandle),
    nest: &mut LocalNest<'_, '_>,
    range: InternalRange,
    mode: TurnMode,
) -> Result<SpanId, Error> {
    nest.check_span_reservation(range)?;
    let source = HoldingSource::from(source).discover()?;
    let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = work.plan();
    nest.plan_span_reservation(&mut plan);
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let grant = source.holding(held)?;
        Ok(nest.reserve_span_held(held, range, grant)?)
    })?
}
