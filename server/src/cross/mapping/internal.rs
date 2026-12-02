//! Reservation issuance through a short borrow of the original installed Usage.

use crate::{
    basis::{
        cell::table::CellPage,
        nest::{ContextRef, Error, NestReserve, NestWorker, Qualification},
        pend::{BranchRevoker, DeliveryMode, DirectSlot, HOLDING_TURNS, HoldingAccess},
    },
    metal::{
        memory::mmu::internal::Usage,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use limen_treaty::model::NestRange;

impl<'control, 'scope> NestWorker<'control, 'scope> {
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
        let expected = self.binding.open_processor_context(held)?;
        self.qualification.check_open(held)?;
        match self.usage.installed() {
            Some((_, actual)) if actual == expected => Ok(()),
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
        let permit = NestReserve::for_window(self.binding.id(), window);
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            self.check(held)?;
            receiver.publish(held, permit).map_err(Error::Pend)
        })?
    }

    /// Share the original reservation authorization with a supplied receiver.
    pub fn share_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Share, mode)
    }

    /// Move the original reservation authorization to a supplied receiver.
    pub fn transfer_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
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
        receiver: &'static DirectSlot<NestReserve>,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan)?;
        source.plan(&mut plan).map_err(Error::Pend)?;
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
        receiver: &'static DirectSlot<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 4 }>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan)?;
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let narrowed = self.check_reserve_derivation(held, source, window)?;
            receiver.derive(held, source, narrowed).map_err(Error::Pend)
        })?
    }
}
