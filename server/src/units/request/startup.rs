//! Qualification of the actual service relationship delivered to first User.

use crate::{
    basis::{
        cage::{CageLocator, LocalHandle},
        pend::HoldingAccess,
        unit::UnitId,
    },
    cross::continuation::UnitPool,
    units::request::{Error, Grant, RouteAccess},
    utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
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

native_fixture! {
    impl StartupRoute {
        pub(crate) fn reversed(mut self)->Self {
            self.pair.swap(0,1);
            self
        }
    }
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

#[cfg(limen_target)]
use crate::{
    basis::{
        room::AdmissionId,
        unit::{UnitPermit, UnitRights},
    },
    cross::{admission, continuation::Current, holding::HoldingSource},
};

/// Order closure and grant withdrawal against the real first Enter, not
/// against K's earlier Submit. No Submit authority is required here.
#[cfg(limen_target)]
impl crate::cross::continuation::FirstEnter for StartupRoute {
    #[inline(never)]
    fn authorize(
        &self,
        current: &Current,
        step: &crate::cross::continuation::UserStep,
    ) -> Result<(), crate::cross::continuation::Error> {
        use crate::{
            basis::pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
            cross::continuation::Error as EnterError,
        };
        let service = self
            .discover(current.units, current.id())
            .map_err(|_| EnterError::Protection)?;
        let mut workspace = TurnWorkspace::<{ 2 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        service
            .plan(&mut plan)
            .map_err(|_| EnterError::Protection)?;
        plan.include(&current.units.state);
        plan.include(&current.room.state);
        plan.acquire(TurnMode::Slow, |held| {
            current.check_first_step(held, step)?;
            service
                .check(held, current.id())
                .map_err(|_| EnterError::Protection)
        })?
    }
}

/// The sealed service dependency carried by K. This is not a Submit
/// authority. The real Current, holding and Route are checked on every try.
#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub struct FirstUser {
    pub(crate) kernel: (UnitId, AdmissionId),
    pub(crate) submit: HoldingAccess<UnitPermit>,
    pub(crate) position: &'static crate::basis::unit::FirstAdmission,
    pub(crate) user: UnitId,
    pub(crate) service: &'static StartupRoute,
}

#[cfg(limen_target)]
impl FirstUser {
    pub fn submit(
        self,
        current: &Current,
        authority: HoldingAccess<UnitPermit>,
    ) -> Result<AdmissionId, admission::Error> {
        use crate::{
            basis::pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
            cross::holding::unit::authorize,
        };
        if self.submit != authority {
            return Err(admission::Error::Denied);
        }
        let occupancy = current.occupancy().map_err(|_| admission::Error::Denied)?;
        let service = self
            .service
            .discover(current.units, self.user)
            .map_err(|_| admission::Error::Denied)?;
        let authority = HoldingSource::from(authority).discover()?;
        let mut workspace = TurnWorkspace::<{ 3 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        service
            .plan(&mut plan)
            .map_err(|_| admission::Error::Denied)?;
        authority.plan_authority(&mut plan)?;
        plan.include(&current.units.state);
        plan.include(&current.room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let (user, _) = authorize(&authority, held, UnitRights::SUBMIT)?;
            if user != self.user {
                return Err(admission::Error::Denied);
            }
            service
                .check(held, user)
                .map_err(|_| admission::Error::Denied)?;
            let (units, room) = held
                .access_pair(&current.units.state, &current.room.state)
                .expect("startup owners");
            if self.kernel != (occupancy.unit(), occupancy.admission()) {
                return Err(admission::Error::Denied);
            }
            room.check_continuing(occupancy)?;
            admission::submit_first_held(units, room, user, self.position, self.service)
        })?
    }
}

// Published once by the major on its resident stack. Only the first K,
// fixed to that same processor, can consume this request.
static WORK: TurnLock<Option<FirstUser>> = TurnLock::new(None);

pub(crate) fn install_first(work: FirstUser) {
    WORK.acquire(|slot| {
        assert!(slot.is_none());
        *slot = Some(work);
    })
    .expect("install first Kernel work");
}

pub(crate) fn first_kernel(current: &mut Current) -> u64 {
    let launch = WORK
        .acquire(Option::take)
        .unwrap()
        .expect("first Kernel work");
    native_fixture!(@observe { crate::entry::boot::observer::before_submit(current, launch); });
    let _admission = launch
        .submit(current, launch.submit)
        .expect("first User Submit");
    native_fixture!(@observe { crate::entry::boot::observer::after_submit(current, launch, _admission); });
    0
}
