//! Each provider has its own namespace and protected publication scope.
use {
    crate::{
        basis::{
            cage::{self, CageOwner, InitialReceive},
            pend::{self, BranchRevoker, HoldingAccess, PendPool},
            room::{Occupancy, Room},
            unit::{self, UnitId},
        },
        cross::continuation::{ExecutionEntry, UnitPool, check_dispatchers},
        units::request::{
            Contract, DispatchError, Error, Grant, Incoming, PreparedRoute, Provision,
            ReceiptRights, Rejection, RouteAccess, RouteSlot,
        },
        utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace},
    },
    metal::memory::mmu::internal::supports_user_buffer,
    metal::processor::treaty::DispatchSet,
};

/// Publication and withdrawal in one provider namespace. Only the
/// provider constructs it and can advance its retained business decisions.
pub struct Routes {
    pub(in crate::units) units: &'static UnitPool,
    pub(in crate::units) supply: Provision,
    contract: Contract,
}

pub struct RouteTarget<'a> {
    pub unit: UnitId,
    pub cage: &'a CageOwner,
    pub receive: InitialReceive,
    pub rights: ReceiptRights,
}

impl Routes {
    pub(super) fn describe_route(
        &self,
        id: crate::units::request::RouteId,
    ) -> limen_treaty::routing::InspectedRoute {
        use core::num::NonZeroU64;
        use limen_treaty::{routing::InspectedRoute, start::RouteClass};
        InspectedRoute {
            identity: id.words(),
            contract: NonZeroU64::new(self.contract as u64).expect("business contract"),
            major: self.contract.major(),
            minor: 0,
            class: RouteClass::Business,
        }
    }

    pub(in crate::units) fn new(
        units: &'static UnitPool,
        contract: Contract,
    ) -> Result<Self, Error> {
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
        plan.include(&self.units.state);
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

    pub(in crate::units) fn check_dispatcher(
        &self,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<(), DispatchError> {
        room.check_scope(self.units.scope)?;
        check_dispatchers(room, dispatchers).map_err(|_| DispatchError::WrongDispatcher)?;
        dispatchers
            .resident_dispatcher()
            .map_err(|_| DispatchError::WrongDispatcher)?;
        Ok(())
    }

    pub(in crate::units) fn call_cage(
        &self,
        held: &mut TurnAccess<'_>,
        unit: unit::UnitId,
        cage: cage::CageLocator,
    ) -> Result<cage::BindingRef, Rejection> {
        let units = held.access(&self.units.state).ok_or(Rejection::Stale)?;
        let (binding, _) = units.live(unit).map_err(|_| Rejection::Stale)?;
        let binding = binding.cage.as_ref().ok_or(Rejection::Stale)?;
        if binding.reference() != cage {
            return Err(Rejection::Stale);
        }
        Ok(binding.proof())
    }

    pub(in crate::units) fn check_route(
        &self,
        owner: &RouteAccess,
        held: &mut TurnAccess<'_>,
        request: Incoming,
        discovered: HoldingAccess<Grant>,
    ) -> Result<cage::BindingRef, Rejection> {
        let binding = self.call_cage(held, request.call.unit(), request.cage)?;
        let route = request
            .cage
            .holding::<Grant>(held, request.entry, Some(binding))
            .map_err(reject_cage)?;
        if route != discovered
            || route.pend_id() != request.pend
            || !owner.matches_route(
                route
                    .resolve(held)
                    .map_err(reject_pend)?
                    .request_route()
                    .map_err(|_| Rejection::Denied)?,
            )
        {
            return Err(Rejection::Denied);
        }
        Ok(binding)
    }
}

impl From<TurnAcquireError> for Rejection {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Capacity,
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Denied,
        }
    }
}

pub(in crate::units) fn reject_cage(error: cage::Error) -> Rejection {
    match error {
        cage::Error::Acquire(error) => error.into(),
        cage::Error::Pend(error) => reject_pend(error),
        cage::Error::Capacity | cage::Error::IdentityExhausted => Rejection::Capacity,
        cage::Error::TypeMismatch | cage::Error::WrongAudience | cage::Error::Protection => {
            Rejection::Denied
        }
        _ => Rejection::Stale,
    }
}

pub(in crate::units) fn reject_pend(error: pend::Error) -> Rejection {
    match error {
        pend::Error::Exhausted => Rejection::Stale,
        pend::Error::Acquire(error) => error.into(),
        pend::Error::Capacity | pend::Error::IdentityExhausted | pend::Error::OrdinalExhausted => {
            Rejection::Capacity
        }
        _ => Rejection::Denied,
    }
}
