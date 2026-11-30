//! Execution-bound admission and delivery for Nest reservations.

use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        nest::{self, LocalNest, NestIssuer, NestReserve, SpanId},
        pend::{BranchRevoker, DeliveryMode, HOLDING_TURNS, HoldingAccess, RecordSlot},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};
use limen_treaty::model::InternalRange;

use super::{CAGE_HOLDING_TURNS, CageSource, Error, HoldingSource};

impl NestIssuer {
    pub fn share_reserve_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_reserve_to_cage(source.into(), owner, receive, DeliveryMode::Share, mode)
    }

    pub fn transfer_reserve_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_reserve_to_cage(source.into(), owner, receive, DeliveryMode::Transfer, mode)
    }

    fn deliver_reserve_to_cage(
        &self,
        source: HoldingSource<'_, NestReserve>,
        owner: &CageOwner,
        receive: LocalReceive,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive)?;
        let source = source.discover()?;
        let mut workspace = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS + 1 }>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan);
        source.plan(&mut plan)?;
        delivery.plan(&mut plan);
        plan.acquire(mode, |held| {
            let source = source.holding(held)?;
            self.check_reserve_delivery(held, source)?;
            Ok(delivery.deliver(held, source, delivery_mode)?)
        })?
    }

    /// Jointly publish a narrowed child in separately supplied root storage
    /// and install its first holding in the exact internal receiving slot.
    pub fn derive_reserve_to_cage(
        &self,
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
        self.plan_reserve_issuer(&mut plan);
        source.plan(&mut plan)?;
        delivery.plan(&mut plan);
        storage.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let narrowed = self.check_reserve_derivation(held, source, window)?;
            Ok(delivery.derive(held, source, storage, narrowed)?)
        })?
    }
}

impl CageSource<'_> {
    pub fn reserve_nest_span(
        self,
        handle: LocalHandle,
        nest: &mut LocalNest<'_, '_>,
        range: InternalRange,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        nest.check_span_reservation(range)?;
        let source = HoldingSource::from((self, handle)).discover()?;
        let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        nest.plan_span_reservation(&mut plan);
        source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let grant = source.holding(held)?;
            Ok(nest.reserve_span_held(held, range, grant)?)
        })?
    }
}
