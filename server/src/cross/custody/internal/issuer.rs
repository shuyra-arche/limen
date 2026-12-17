//! Reservation issuance through a short borrow of the original installed Usage.

use limen_treaty::model::NestRange;
use {
    crate::{
        basis::{
            cage::{Delivery, LocalHandle},
            cell::table::CellPage,
            flat::BoundSource,
            nest::{DeckLocator, Error, NestReserve, Qualification},
            pend::{
                BranchRevoker, DeliveryMode, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS,
                HoldingAccess, HoldingSlot, PendPool, RootSupply,
            },
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::memory::mmu::internal::Usage,
};

impl<'control, 'scope> super::Custody<'control, 'scope> {
    /// Borrow the actual installed Usage through a reservation issuance operation.
    pub fn reserve_issuer(&self) -> ReserveIssuer<'_, 'control, 'scope> {
        ReserveIssuer::new(self.binding(), self.installed_usage(), self.qualification())
    }
}

/// The original installed usage stays borrowed through reservation publication.
pub struct ReserveIssuer<'borrow, 'control, 'scope> {
    binding: DeckLocator,
    usage: &'borrow Usage<'control, 'scope, CellPage>,
    qualification: &'static Qualification,
}

impl<'borrow, 'control, 'scope> ReserveIssuer<'borrow, 'control, 'scope> {
    pub(super) fn new(
        binding: DeckLocator,
        usage: &'borrow Usage<'control, 'scope, CellPage>,
        qualification: &'static Qualification,
    ) -> Self {
        Self {
            binding,
            usage,
            qualification,
        }
    }

    pub(super) fn reserve_user_recovery(
        &self,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        window: &crate::basis::flat::RecoveryWindow<'_>,
        ceiling: crate::basis::cell::Rights,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        let ranges = super::range(range);
        let bytes = metal::memory::mmu::internal::PAGE_BYTES;
        if !range.start().get().is_multiple_of(bytes)
            || !range.length().get().is_multiple_of(bytes)
            || window.coordinates().granule.get() != bytes
            || !self.usage.supports_user_window(ranges)
            || !self.usage.admits_span(ranges, mode).map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let source = window
            .for_extent(metal::model::ByteLength::new(range.length().get()))
            .map_err(Error::Flat)?;
        let mut space = TurnWorkspace::<{ 2 + BoundSource::TURNS + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS + HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        self.plan_reserve_issuer(&mut plan)?;
        grant.plan(&mut plan).map_err(Error::Pend)?;
        source.plan(&mut plan).map_err(Error::Flat)?;
        plan.acquire(mode, |held| {
            self.check(held)?;
            self.binding.reserve_recoverable_span_held(
                held,
                range,
                grant,
                source,
                ceiling,
                Audience::User(self.binding.deck()),
            )
        })?
    }

    fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.binding.check_open(held)?;
        self.qualification.check_open(held)?;
        match self.usage.installed() {
            Some((_, actual)) if actual.is_current() => Ok(()),
            _ => Err(Error::Scope),
        }
    }

    /// Issue directly from the actual shared Pend pool to an independent
    /// holding position. Both are admitted with the original Nest Origin.
    pub fn issue_reserve(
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
            NestReserve::publish(self.binding, held, supply, window)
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

    pub(crate) fn derive_reserve_delivery(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<NestReserve>,
        pool: &'static PendPool<NestReserve>,
        receiver: Delivery,
        window: NestRange,
    ) -> Result<(LocalHandle, BranchRevoker), Error> {
        self.check(held)?;
        NestReserve::derive_to_cage(self.binding, held, source, pool, receiver, window)
    }

    fn deliver_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static HoldingSlot<NestReserve>,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_reserve_issuer(&mut plan)?;
        source.plan_authority(&mut plan).map_err(Error::Pend)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check_reserve_delivery(held, source)?;
            source
                .deliver(held, receiver, delivery_mode)
                .map_err(Error::Pend)
        })?
    }

    /// Issue a child with a range contained in the exact live parent.
    pub fn derive_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        pool: &'static PendPool<NestReserve>,
        receiver: &'static HoldingSlot<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 4 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_reserve_issuer(&mut plan)?;
        source.plan(&mut plan).map_err(Error::Pend)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check(held)?;
            NestReserve::derive(self.binding, held, source, pool, receiver, window)
        })?
    }
}

use crate::basis::nest::{SpanId, bond::Audience};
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
        self.reserve_recovery(range, grant, window, ceiling, Audience::Supervisor, mode)
    }

    /// Reserve an original User recovery range for this installed Deck.
    /// Subsequent Pager publication cannot change its visibility.
    ///
    /// # Safety
    /// The trusted owner authorizes User access in this exact Deck to the
    /// contents recoverable through the supplied window and rights.
    pub unsafe fn reserve_user_recoverable_span(
        &mut self,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        window: &crate::basis::flat::RecoveryWindow<'_>,
        ceiling: crate::basis::cell::Rights,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.reserve_issuer()
            .reserve_user_recovery(range, grant, window, ceiling, mode)
    }

    fn reserve_recovery(
        &mut self,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        window: &crate::basis::flat::RecoveryWindow<'_>,
        ceiling: crate::basis::cell::Rights,
        audience: Audience,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        if window.coordinates().granule.get() != metal::memory::mmu::internal::PAGE_BYTES {
            return Err(Error::Scope);
        }
        let source = window
            .for_extent(metal::model::ByteLength::new(range.length().get()))
            .map_err(Error::Flat)?;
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
                .reserve_recoverable_span_held(held, range, grant, source, ceiling, audience)
        })?
    }
    pub fn settle_recovery_source(&mut self, id: SpanId, mode: TurnMode) -> Result<(), Error> {
        self.binding().settle_recovery_source(id, mode)
    }
}

/// Progress the original binding from its Flat-side record. The locator
/// does not authorize new recovery or access to the protected contents.
pub fn settle_flat_recovery_source(
    flat: &crate::basis::flat::Flat,
    span: SpanId,
    mode: TurnMode,
) -> Result<(), Error> {
    let original = flat
        .recovery_locator()
        .map_err(Error::Flat)?
        .filter(|original| original.span() == span)
        .ok_or(Error::Gone)?;
    original.settle(Some(flat.id()), mode)
}
