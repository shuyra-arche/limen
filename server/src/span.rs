//! Joint Nest reservation, typed holding and Cage delivery.

use crate::{
    basis::{
        cage::{self, CageOwner, Delivery, LocalHandle, LocalReceive},
        mapping::{self, NestReserve, SpanId},
        pend::{
            self, BranchRevoker, DeliveryMode, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, PendPool,
        },
    },
    utils::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};
use limen_treaty::model::NestRange;

use crate::cross::{
    holding::HoldingSource,
    holding::{Admission, CAGE_AUTHORITY_TURNS, CAGE_HOLDING_TURNS},
    holding::{CageSource, SourceError},
};
use crate::custody::internal::ReserveIssuer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Source(SourceError),
    Cage(cage::Error),
    Nest(mapping::Error),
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

impl From<mapping::Error> for Error {
    fn from(error: mapping::Error) -> Self {
        Self::Nest(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        match error {
            pend::Error::Acquire(TurnAcquireError::Busy) => Self::Acquire(TurnAcquireError::Busy),
            other => Self::Pend(other),
        }
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

/// An exact source and destination discovered for reservation delivery.
/// It may outlive the current dispatch. Commit rechecks both positions,
/// the exact live Unit and binding, and the Nest's native admission.
pub struct ReserveDelivery {
    source: Admission<NestReserve>,
    destination: Delivery,
}

impl ReserveDelivery {
    pub fn prepare<'source>(
        source: impl Into<HoldingSource<'source, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
    ) -> Result<Self, Error> {
        let destination = owner.delivery(receive)?;
        let source = source.into().discover()?;
        Ok(Self {
            source,
            destination,
        })
    }

    pub fn share(
        self,
        issuer: &ReserveIssuer<'_, '_, '_>,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.commit(issuer, DeliveryMode::Share, mode)
    }

    pub fn transfer(
        self,
        issuer: &ReserveIssuer<'_, '_, '_>,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.commit(issuer, DeliveryMode::Transfer, mode)
    }

    fn commit(
        self,
        issuer: &ReserveIssuer<'_, '_, '_>,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let mut workspace = TurnWorkspace::<{ 2 + CAGE_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        issuer.plan_reserve_issuer(&mut plan)?;
        self.source.plan_authority(&mut plan)?;
        self.destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            let source = self.source.holding(held)?;
            issuer.check_reserve_delivery(held, source)?;
            Ok(self.destination.deliver(held, source, delivery_mode)?)
        })?
    }
}

impl ReserveIssuer<'_, '_, '_> {
    pub fn share_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        ReserveDelivery::prepare(source, owner, receive)?.share(self, mode)
    }

    pub fn transfer_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        ReserveDelivery::prepare(source, owner, receive)?.transfer(self, mode)
    }

    /// Jointly publish a narrowed child from the actual record supply and
    /// install its first holding in the exact internal receiving slot.
    pub fn derive_to_cage(
        &self,
        source: HoldingAccess<NestReserve>,
        pool: &'static PendPool<NestReserve>,
        owner: &CageOwner,
        receive: LocalReceive,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(LocalHandle, BranchRevoker), Error> {
        let delivery = owner.delivery(receive)?;
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS + 1 + 2 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_reserve_issuer(&mut plan)?;
        source.plan(&mut plan)?;
        delivery.plan(&mut plan);
        pool.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            self.derive_reserve_delivery(held, source, pool, delivery, window)
                .map_err(|error| match error {
                    mapping::Error::Cage(error) => Error::Cage(error),
                    other => Error::Nest(other),
                })
        })?
    }
}

impl crate::custody::internal::Custody<'_, '_> {
    pub fn reserve_from_cage(
        &mut self,
        source: (CageSource<'_>, LocalHandle),
        range: NestRange,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let source = HoldingSource::from(source).discover()?;
        let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
        let mut pins = [const { None }; CAGE_HOLDING_TURNS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_span_reservation(&mut plan);
        source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let grant = source.holding(held)?;
            Ok(self.reserve_span_held(held, range, grant)?)
        })?
    }
}
