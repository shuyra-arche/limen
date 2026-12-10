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
    fn describe_route(id: crate::basis::service::RouteId) -> limen_treaty::routing::InspectedRoute {
        use core::num::NonZeroU64;
        use limen_treaty::{routing::InspectedRoute, start::RouteClass};
        // This provider issues only the Execution business provision.
        InspectedRoute {
            identity: id.words(),
            contract: NonZeroU64::new(4097).expect("Execution contract"),
            major: 1,
            minor: 0,
            class: RouteClass::Business,
        }
    }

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
        let native = self
            .units
            .state
            .acquire(|units| {
                units
                    .live(target.unit)
                    .map(|(binding, _)| binding.memory.native())
            })
            .map_err(Error::from)??;
        // Aperture appointment is write-once for the original Source. A
        // provision does not gain the operation after it has been published.
        let inspect = if let Some(binding) = native {
            let mut probe = TurnWorkspace::<3>::new();
            let mut plan = probe.plan();
            binding.plan(&mut plan).map_err(|_| Error::Protection)?;
            plan.acquire(mode, |held| {
                binding.boot_words(held).map(|words| words.is_some())
            })?
            .map_err(|_| Error::Protection)?
        } else {
            false
        };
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
            if binding.memory.native().map(|binding| binding.original.id)
                != native.map(|binding| binding.original.id)
            {
                return Err(Error::Protection);
            }
            route.publish(held, &self.supply, target.unit.binding(), inspect)
        })?
    }
}
