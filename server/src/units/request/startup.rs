//! Qualification of the actual service relationship delivered to first User.

use crate::{
    basis::{
        cage::{CageLocator, LocalHandle},
        pend::HoldingAccess,
        unit::UnitId,
    },
    cross::continuation::UnitPool,
    units::request::{Error, Grant, RouteAccess},
    utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::Routes;

/// The original provider, its resident Route and the two installed grants
/// required by the startup program. Possession does not open the service.
#[derive(Clone, Copy)]
pub struct StartupRoute {
    provider: &'static Routes,
    route: &'static RouteAccess,
    cage: CageLocator,
    pair: [LocalHandle; 2],
}

impl StartupRoute {
    pub(in crate::units) const fn new(
        provider: &'static Routes,
        route: &'static RouteAccess,
        cage: CageLocator,
        pair: [LocalHandle; 2],
    ) -> Self {
        Self {
            provider,
            route,
            cage,
            pair,
        }
    }

    pub(crate) fn discover(self, units: &UnitPool, user: UnitId) -> Result<AuthorizedRoute, Error> {
        if !core::ptr::eq(self.provider.units, units) {
            return Err(Error::Denied);
        }
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        self.cage.plan(&mut plan);
        plan.include(&units.state);
        let grants = plan.acquire(TurnMode::Slow, |held| self.holdings(held, user))??;
        Ok(AuthorizedRoute {
            source: self,
            grants,
        })
    }

    fn holdings(
        self,
        held: &mut TurnAccess<'_>,
        user: UnitId,
    ) -> Result<[HoldingAccess<Grant>; 2], Error> {
        let proof = self
            .provider
            .call_cage(held, user, self.cage)
            .map_err(|_| Error::Denied)?;
        Ok([
            self.cage
                .holding::<Grant>(held, self.pair[0], Some(proof))?,
            self.cage
                .holding::<Grant>(held, self.pair[1], Some(proof))?,
        ])
    }
}

pub(crate) struct AuthorizedRoute {
    source: StartupRoute,
    grants: [HoldingAccess<Grant>; 2],
}

impl AuthorizedRoute {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.cage.plan(plan);
        self.source.route.plan_call(plan);
        for grant in self.grants {
            grant.plan_authority(plan)?;
        }
        Ok(())
    }

    pub(crate) fn check(&self, held: &mut TurnAccess<'_>, user: UnitId) -> Result<(), Error> {
        let source = self.source;
        let pair = self.grants;
        if source.holdings(held, user)? != pair
            || source
                .route
                .work(held, &source.provider.supply)?
                .admit()
                .is_err()
        {
            return Err(Error::Denied);
        }
        let route = pair[0].resolve(held)?.request_route()?;
        let receipt = pair[1].resolve(held)?;
        if !source.route.matches_route(route) {
            return Err(Error::Denied);
        }
        route.identify(
            held,
            receipt,
            user.binding(),
            super::ReceiptRights::FULL,
            false,
        )?;
        Ok(())
    }
}
