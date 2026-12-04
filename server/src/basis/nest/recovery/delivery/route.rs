//! The original fault route and both discoverable sides of its registration.
use super::super::*;
use super::{Owner, Push, Queue};
use crate::basis::pend::{HoldingAccess, Registration, UseTarget};
use crate::metal::sync::treaty::TurnAccess;

#[derive(Clone, Copy)]
pub(super) struct RouteUse {
    pub(super) nest: &'static Nest,
    pub(super) span: SpanId,
    pub(super) grant: Registration,
}

impl Owner {
    pub fn close_route_at(
        &self,
        at: usize,
        mode: TurnMode,
    ) -> Result<(), crate::basis::nest::Error> {
        let route = self.queue.0.acquire(|s| {
            if s.open {
                return Err(crate::basis::nest::Error::Busy);
            }
            s.routes
                .get(at)
                .copied()
                .ok_or(crate::basis::nest::Error::Capacity)
        })??;
        if let Some(r) = route {
            r.nest.settle_delivery_route(r.span, r.grant, mode)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis::nest) struct FaultRoute {
    pub(in crate::basis::nest) queue: &'static Queue,
    pub(in crate::basis::nest) grant: Registration,
    index: usize,
    closing: bool,
}

impl Nest {
    /// Bind a pre-existing sender grant to this exact recoverable Span.
    /// The authority to configure the original reservation is checked jointly.
    pub fn configure_fault_route(
        &'static self,
        span: SpanId,
        reserve: HoldingAccess<NestReserve>,
        push: HoldingAccess<Push>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        push.plan(&mut plan).map_err(Error::Pend)?;
        let queue = plan.acquire(mode, |held| {
            push.resolve(held).map(|p| p.queue).map_err(Error::Pend)
        })??;
        let source = self.state.acquire(|s| s.recovery_for(span))??;
        let mut work = TurnWorkspace::<{ 8 + 2 * HOLDING_TURNS + pend::MAX_DEPTH }>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("original Nest");
        plan.insert(&queue.0).expect("original queue");
        if let Some(prior) = source.route {
            plan.insert(&prior.queue.0).expect("original queue");
            prior.grant.plan_branch(&mut plan);
        }
        source.source.plan(&mut plan).map_err(Error::Flat)?;
        let reservation = self
            .state
            .acquire(|s| s.address.spans.authorization(span))??
            .ok_or(Error::State)?;
        if reservation.branch_id() != reserve.branch_id() {
            return Err(Error::Scope);
        }
        reservation.plan_admission(&mut plan).map_err(Error::Pend)?;
        reserve.plan(&mut plan).map_err(Error::Pend)?;
        push.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let authority = reserve.resolve(held).map_err(Error::Pend)?;
            if !core::ptr::eq(push.resolve(held).map_err(Error::Pend)?.queue, queue) {
                return Err(Error::Scope);
            }
            source.source.validate(held).map_err(Error::Flat)?;
            reservation.check_admission(held).map_err(Error::Pend)?;
            let state = held.access(&self.state).expect("original Nest");
            let observation = state.address.spans.observe(span)?;
            if state.record(span.0.scope())?.phase != Phase::Open
                || observation.phase != SpanPhase::Open
            {
                return Err(Error::Shut);
            }
            if !authority.admits(span.0.scope(), observation.range) {
                return Err(Error::Scope);
            }
            if state.recovery_for(span)?.route.map(|r| r.grant) != source.route.map(|r| r.grant) {
                return Err(Error::Busy);
            }
            let queue_state = held.access(&queue.0).expect("original queue");
            if !queue_state.open {
                return Err(Error::Shut);
            }
            let index = match source.route {
                Some(prior) if core::ptr::eq(prior.queue, queue) => prior.index,
                _ => queue_state
                    .routes
                    .iter()
                    .position(Option::is_none)
                    .ok_or(Error::Capacity)?,
            };
            if let Some(prior) = source.route {
                let record = held.access(&prior.queue.0).expect("original queue").routes
                    [prior.index]
                    .ok_or(Error::Gone)?;
                if record.grant != prior.grant || record.span != span {
                    return Err(Error::Gone);
                }
                if prior.grant.branch_id() == push.branch_id() && core::ptr::eq(prior.queue, queue)
                {
                    return Ok(());
                }
            }
            let grant = push
                .register_use(held, NestId::use_target::<FaultRoute>(span.0))
                .map_err(Error::Pend)?;
            if let Some(prior) = source.route {
                prior
                    .grant
                    .unregister(held)
                    .expect("live owner retained original registration");
                held.access(&prior.queue.0).expect("original queue").routes[prior.index] = None;
            }
            held.access(&queue.0).expect("original queue").routes[index] = Some(RouteUse {
                nest: self,
                span,
                grant,
            });
            held.access(&self.state)
                .expect("original Nest")
                .recovery_mut(span)?
                .route = Some(FaultRoute {
                queue,
                grant,
                index,
                closing: false,
            });
            Ok(())
        })?
    }

    /// Owner-selected withdrawal. An old settlement must name its exact registration.
    pub(in crate::basis::nest::recovery) fn remove_fault_route(
        &self,
        span: SpanId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let route = self
            .state
            .acquire(|s| s.recovery_for(span)?.route.ok_or(Error::Gone))??;
        self.drop_fault_route(span, route, mode)
    }

    /// Independently settle the exact PUSH branch after revocation discovery.
    pub fn settle_fault_route(&self, span: SpanId, mode: TurnMode) -> Result<(), Error> {
        let route = self
            .state
            .acquire(|s| s.recovery_for(span)?.route.ok_or(Error::Gone))??;
        if !route.closing {
            return Err(Error::Busy);
        }
        self.drop_fault_route(span, route, mode)
    }

    fn drop_fault_route(
        &self,
        span: SpanId,
        route: FaultRoute,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("original Nest");
        plan.insert(&route.queue.0).expect("original queue");
        route.grant.plan_branch(&mut plan);
        plan.acquire(mode, |held| {
            if held
                .access(&self.state)
                .expect("original Nest")
                .recovery_for(span)?
                .route
                .is_none_or(|r| r.grant != route.grant)
            {
                return Err(Error::Gone);
            }
            let queue_state = held.access(&route.queue.0).expect("original queue");
            if queue_state.routes[route.index]
                .is_none_or(|r| r.span != span || r.grant != route.grant)
            {
                return Err(Error::Gone);
            }
            route.grant.unregister(held).map_err(Error::Pend)?;
            held.access(&route.queue.0).expect("original queue").routes[route.index] = None;
            held.access(&self.state)
                .expect("original Nest")
                .recovery_mut(span)?
                .route = None;
            Ok(())
        })?
    }

    fn settle_delivery_route(
        &self,
        span: SpanId,
        grant: Registration,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let route = self.state.acquire(|s| {
            s.recovery_for(span)?
                .route
                .filter(|r| r.grant == grant)
                .ok_or(Error::Gone)
        })??;
        self.drop_fault_route(span, route, mode)
    }
}
impl super::super::super::State {
    fn recovery_mut(&mut self, id: SpanId) -> Result<&mut Recovery, Error> {
        self.recovery
            .sources
            .iter_mut()
            .flatten()
            .find(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    pub(in crate::basis::nest) fn revoke_fault_route(
        &mut self,
        nest: NestId,
        target: UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(key) = nest.use_identity::<FaultRoute>(target) else {
            return Ok(false);
        };
        let route = self
            .recovery_mut(SpanId(key))?
            .route
            .as_mut()
            .filter(|r| r.grant == grant)
            .ok_or(Error::Gone)?;
        route.closing = true;
        Ok(true)
    }
}
impl FaultRoute {
    pub(in crate::basis::nest) fn check(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if self.closing {
            return Err(Error::Shut);
        }
        self.grant.check_admission(held).map_err(Error::Pend)?;
        self.queue.preflight(held).map_err(Error::Delivery)
    }
}
