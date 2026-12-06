//! Reservation issuance through a short borrow of the original installed Usage.

use crate::{
    basis::{
        cell::table::CellPage,
        flat::BoundSource,
        nest::{ContextRef, Error, NestReserve, Qualification},
        pend::{
            BranchRevoker, DeliveryMode, DirectSlot, HOLDING_PINS, HOLDING_TURNS, HoldingAccess,
            HoldingSlot, RootSupply,
        },
    },
    metal::{
        memory::mmu::internal::Usage,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use limen_treaty::model::NestRange;

impl<'control, 'scope> super::Custody<'control, 'scope> {
    /// Borrow the actual installed Usage through a reservation issuance operation.
    pub fn reserve_issuer(&self) -> ReserveIssuer<'_, 'control, 'scope> {
        ReserveIssuer::new(self.binding(), self.installed_usage(), self.qualification())
    }
}

/// The original installed usage stays borrowed through reservation publication.
pub struct ReserveIssuer<'borrow, 'control, 'scope> {
    binding: ContextRef,
    usage: &'borrow Usage<'control, 'scope, CellPage>,
    qualification: &'static Qualification,
}

impl<'borrow, 'control, 'scope> ReserveIssuer<'borrow, 'control, 'scope> {
    fn new(
        binding: ContextRef,
        usage: &'borrow Usage<'control, 'scope, CellPage>,
        qualification: &'static Qualification,
    ) -> Self {
        Self {
            binding,
            usage,
            qualification,
        }
    }

    fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.binding.check_open(held)?;
        self.qualification.check_open(held)?;
        match self.usage.installed() {
            Some((_, actual)) if actual.is_current() => Ok(()),
            _ => Err(Error::Scope),
        }
    }

    /// Install an independent, revocable RESERVE root in the supplied actual
    /// receiver. Every reservation still validates its exact native layout.
    pub fn issue_reserve(
        &self,
        receiver: &'static DirectSlot<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan)?;
        self.binding.owner().plan_origin(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            self.check(held)?;
            NestReserve::publish(self.binding, held, receiver, window)
        })?
    }

    /// Issue directly from the actual shared Pend pool to an independent
    /// holding position. Both are admitted with the original Nest Origin.
    pub fn issue_pooled_reserve(
        &self,
        supply: RootSupply<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan)?;
        self.binding.owner().plan_origin(&mut plan)?;
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check(held)?;
            NestReserve::publish_pooled(self.binding, held, supply, window)
        })?
    }

    /// Share the original reservation authorization with a supplied receiver.
    pub fn share_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static HoldingSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Share, mode)
    }

    /// Move the original reservation authorization to a supplied receiver.
    pub fn transfer_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static HoldingSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Transfer, mode)
    }

    pub(crate) fn plan_reserve_issuer(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(self.binding.state())
            .expect("original installed Nest");
        self.qualification.plan(plan)
    }

    pub(crate) fn check_reserve_delivery(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<NestReserve>,
    ) -> Result<NestReserve, Error> {
        self.check(held)?;
        let permit = source.resolve(held).map_err(Error::Pend)?;
        if !permit.belongs_to(self.binding.id()) {
            return Err(Error::Scope);
        }
        Ok(permit)
    }

    pub(crate) fn check_reserve_derivation(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<NestReserve>,
        window: NestRange,
    ) -> Result<NestReserve, Error> {
        self.check_reserve_delivery(held, source)?.narrow(window)
    }

    fn deliver_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static HoldingSlot<NestReserve>,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_reserve_issuer(&mut plan)?;
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check_reserve_delivery(held, source)?;
            let receiver = receiver.prepare(held).map_err(Error::Pend)?;
            source
                .deliver_to(held, receiver, delivery_mode)
                .map_err(Error::Pend)
        })?
    }

    /// Issue a child with a range contained in the exact live parent.
    pub fn derive_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 4 }>::new();
        let mut pins = [const { None }; HOLDING_TURNS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_reserve_issuer(&mut plan)?;
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let narrowed = self.check_reserve_derivation(held, source, window)?;
            receiver.derive(held, source, narrowed).map_err(Error::Pend)
        })?
    }
}

use crate::basis::nest::SpanId;
impl super::Custody<'_, '_> {
    pub fn reserve_span_authorized(
        &mut self,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_TURNS];
        let mut plan = space.plan_with_pins(&mut pins);
        self.plan_span_reservation(&mut plan);
        grant.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| self.reserve_span_held(held, range, grant))?
    }
    pub(crate) fn plan_span_reservation(&self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(self.binding().state()).expect("original Nest");
    }
    pub(crate) fn reserve_span_held(
        &self,
        held: &mut TurnAccess<'_>,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
    ) -> Result<SpanId, Error> {
        self.payload
            .root
            .installed()
            .filter(|(_, native)| native.is_current())
            .ok_or(Error::Scope)?;
        self.binding().reserve_span_held(held, range, grant)
    }
    pub fn reserve_recoverable_span(
        &mut self,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        window: &crate::basis::flat::RecoveryWindow<'_>,
        ceiling: crate::basis::cell::Rights,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        if window.granule().get() != crate::metal::memory::mmu::internal::PAGE_BYTES {
            return Err(Error::Scope);
        }
        let source = window.for_extent(range.length()).map_err(Error::Flat)?;
        let mut space = TurnWorkspace::<{ 1 + BoundSource::TURNS + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS + HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        self.plan_span_reservation(&mut plan);
        grant.plan(&mut plan).map_err(Error::Pend)?;
        source.plan(&mut plan).map_err(Error::Flat)?;
        plan.acquire(mode, |held| {
            self.payload
                .root
                .installed()
                .filter(|(_, native)| native.is_current())
                .ok_or(Error::Scope)?;
            self.binding()
                .reserve_recoverable_span_held(held, range, grant, source, ceiling)
        })?
    }
    pub fn settle_recovery_source(&mut self, id: SpanId, mode: TurnMode) -> Result<(), Error> {
        self.binding().settle_recovery_source(id, mode)
    }
}
