//! Execution owns Submit. Provider return and inspection use the same
//! request relationship as the original caller.
mod startup;
use crate::{
    basis::{
        cage::CageOwner,
        pend::{self, PendPool},
        room::{Occupancy, Room},
    },
    cross::continuation::UnitPool,
    units::request::{
        self, Contract, DispatchError, Grant, RouteAccess, RouteSlot, RouteTarget, Routes,
    },
    utils::sync::treaty::TurnMode,
};
use metal::processor::treaty::DispatchSet;
pub use startup::StartupRoute;
mod submit;

pub struct ExecutionProvider {
    routes: Routes,
}

impl ExecutionProvider {
    pub fn new(units: &'static UnitPool) -> Result<Self, request::Error> {
        Ok(Self {
            routes: Routes::new(units, Contract::Execution)?,
        })
    }

    pub fn open(
        &self,
        issuer: &CageOwner,
        slot: &'static RouteSlot,
        records: &'static PendPool<Grant>,
        target: RouteTarget<'_>,
        mode: TurnMode,
    ) -> Result<RouteAccess, request::Error> {
        self.routes.open(issuer, slot, records, target, mode)
    }

    pub fn open_with_observer(
        &self,
        issuer: &CageOwner,
        slot: &'static RouteSlot,
        records: &'static PendPool<Grant>,
        target: RouteTarget<'_>,
        observer: RouteTarget<'_>,
        mode: TurnMode,
    ) -> Result<(RouteAccess, pend::BranchRevoker), request::Error> {
        self.routes
            .open_with_observer(issuer, slot, records, target, observer, mode)
    }

    pub fn withdraw_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        call: Occupancy,
    ) -> Result<(), DispatchError> {
        self.routes.withdraw_call(route, room, call)
    }

    /// Advance the original request and a pending execution return.
    pub fn service_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        let committed = self.commit_call(route, room, dispatchers)?;
        let returned = self.recover_call(route, room, dispatchers)?;
        Ok(committed || returned)
    }

    pub fn recover_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        self.routes.recover_call(route, room, dispatchers)
    }
}
