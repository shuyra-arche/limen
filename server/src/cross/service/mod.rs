//! The initial Execution provider's protected publication boundary.

pub(super) mod call;
pub(super) mod identify;
pub use call::ServiceError;

use crate::{
    basis::{
        cage::{CageOwner, InitialReceive},
        pend::PendPool,
        service::{Error, Grant, PreparedRoute, Provision, ReceiptRights, RouteAccess, RouteSlot},
        unit::UnitId,
    },
    cross::continuation::{ExecutionEntry, UnitPool},
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

/// Trusted fixed-local scope over the actual Execution provider's records.
pub struct ExecutionProvider {
    units: &'static UnitPool,
    supply: Provision,
}

pub struct RouteTarget<'a> {
    pub unit: UnitId,
    pub cage: &'a CageOwner,
    pub receive: InitialReceive,
    pub rights: ReceiptRights,
}

impl ExecutionProvider {
    pub fn new(units: &'static UnitPool) -> Result<Self, Error> {
        Ok(Self {
            units,
            supply: Provision::new()?,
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
        let route = PreparedRoute::new(
            issuer,
            slot,
            records,
            target.cage,
            target.receive,
            target.rights,
        )?;
        let mut workspace = TurnWorkspace::<7>::new();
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
            route.publish(held, &self.supply, target.unit.binding())
        })?
    }
}
