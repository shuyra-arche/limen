//! The initial Execution provider's protected publication boundary.

pub(super) mod call;
pub(super) mod identify;
pub use call::ServiceError;
mod sign;
pub use sign::SignProvider;
#[cfg(limen_target)]
mod startup;
#[cfg(limen_target)]
pub use startup::StartupRoute;

use {
    crate::{
        basis::{
            cage::{CageOwner, InitialReceive},
            pend::{BranchRevoker, PendPool},
            service::{
                Contract, Error, Grant, PreparedRoute, Provision, ReceiptRights, RouteAccess,
                RouteSlot,
            },
            unit::UnitId,
        },
        cross::continuation::{ExecutionEntry, UnitPool},
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::memory::mmu::internal::supports_user_buffer,
};

/// Trusted fixed-local scope over the actual Execution provider's records.
pub struct ExecutionProvider {
    units: &'static UnitPool,
    supply: Provision,
    contract: Contract,
}

pub struct RouteTarget<'a> {
    pub unit: UnitId,
    pub cage: &'a CageOwner,
    pub receive: InitialReceive,
    pub rights: ReceiptRights,
}

impl ExecutionProvider {
    fn describe_route(
        &self,
        id: crate::basis::service::RouteId,
    ) -> limen_treaty::routing::InspectedRoute {
        use core::num::NonZeroU64;
        use limen_treaty::{routing::InspectedRoute, start::RouteClass};
        InspectedRoute {
            identity: id.words(),
            contract: NonZeroU64::new(self.contract as u64).expect("business contract"),
            major: 1,
            minor: 0,
            class: RouteClass::Business,
        }
    }

    pub fn new(units: &'static UnitPool) -> Result<Self, Error> {
        Self::for_contract(units, Contract::Execution)
    }

    fn for_contract(units: &'static UnitPool, contract: Contract) -> Result<Self, Error> {
        Ok(Self {
            units,
            supply: Provision::new()?,
            contract,
        })
    }

    /// Trusted initial publication; arbitrary User requests cannot call
    /// this. The provider owns the issuer directory and supplies both roots.
    pub fn open(
        &self,
        issuer: &CageOwner,
        slot: &'static RouteSlot,
        records: &'static PendPool<Grant>,
        target: RouteTarget<'_>,
        mode: TurnMode,
    ) -> Result<RouteAccess, Error> {
        self.publish_route(issuer, slot, records, target, None, mode)
            .map(|(route, _)| route)
    }

    /// Publish one separately authorized Receipt for a different User Unit.
    /// Its receive reservation has one position and carries no Route grant.
    pub fn open_with_observer(
        &self,
        issuer: &CageOwner,
        slot: &'static RouteSlot,
        records: &'static PendPool<Grant>,
        target: RouteTarget<'_>,
        observer: RouteTarget<'_>,
        mode: TurnMode,
    ) -> Result<(RouteAccess, BranchRevoker), Error> {
        if target.unit == observer.unit {
            return Err(Error::Denied);
        }
        self.publish_route(issuer, slot, records, target, Some(observer), mode)
            .map(|(route, revoker)| (route, revoker.expect("published observer")))
    }

    fn publish_route(
        &self,
        issuer: &CageOwner,
        slot: &'static RouteSlot,
        records: &'static PendPool<Grant>,
        target: RouteTarget<'_>,
        observer: Option<RouteTarget<'_>>,
        mode: TurnMode,
    ) -> Result<(RouteAccess, Option<BranchRevoker>), Error> {
        let mut route = PreparedRoute::new(
            issuer,
            slot,
            records,
            target.cage,
            target.receive,
            target.rights,
        )?;
        if let Some(observer) = &observer {
            route = route.with_observer(
                observer.cage,
                observer.receive,
                observer.unit.binding(),
                observer.rights,
            )?;
        }
        let mut workspace = TurnWorkspace::<8>::new();
        let mut plan = workspace.plan();
        let _ = plan.insert(&self.units.state);
        self.supply.plan(&mut plan);
        route.plan(&mut plan);
        plan.acquire(mode, |held| {
            let units = held.access(&self.units.state).ok_or(Error::Protection)?;
            let (binding, _) = units.live(target.unit)?;
            if !matches!(binding.entry, ExecutionEntry::User8004(_))
                || binding
                    .cage
                    .as_ref()
                    .is_none_or(|cage| cage.reference() != target.cage.reference())
            {
                return Err(Error::Denied);
            }
            // Each Buffer invocation qualifies its actual User mapping.
            let inspect = supports_user_buffer() && binding.memory.native().is_some();
            if let Some(observer) = &observer {
                let (binding, _) = units.live(observer.unit)?;
                if !matches!(binding.entry, ExecutionEntry::User8004(_))
                    || binding
                        .cage
                        .as_ref()
                        .is_none_or(|cage| cage.reference() != observer.cage.reference())
                {
                    return Err(Error::Denied);
                }
            }
            route.publish(
                held,
                &self.supply,
                target.unit.binding(),
                self.contract,
                inspect,
            )
        })?
    }
}
