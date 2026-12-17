//! The original fault route and both discoverable sides of its registration.
use super::{Close, Push, Queue, QueuePhase};
use crate::basis::flat::RecoveryWindow;
use crate::basis::nest::{Error, NestId, NestReserve, NestStorage, Phase, SpanId, SpanPhase};
use crate::basis::pend::{self, HOLDING_TURNS};
use crate::basis::pend::{HoldingAccess, RegisteredUse, Registration, UseTarget};
use crate::utils::sync::treaty::{TurnAccess, TurnPlan};
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};

/// The exact delivery position owns the PUSH registration; the Nest
/// keeps only the matching route locator.
pub(super) struct RouteUse {
    pub(super) nest: &'static NestStorage,
    pub(super) span: SpanId,
    grant: RegisteredUse,
}

impl Close {
    pub fn close_route_at(
        &self,
        at: usize,
        mode: TurnMode,
    ) -> Result<(), crate::basis::nest::Error> {
        let route = self.queue.0.acquire(|s| {
            if s.phase != QueuePhase::Shut {
                return Err(crate::basis::nest::Error::Busy);
            }
            Ok(s.routes
                .get(at)
                .ok_or(crate::basis::nest::Error::Capacity)?
                .as_ref()
                .map(|r| (r.nest, r.span, r.grant.locator())))
        })??;
        if let Some((nest, span, grant)) = route {
            nest.settle_delivery_route(span, grant, mode)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis::nest) struct FaultRoute {
    queue: &'static Queue,
    pub(in crate::basis::nest) grant: Registration,
    index: usize,
    closing: bool,
}

impl NestStorage {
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
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        push.plan(&mut plan).map_err(Error::Pend)?;
        let queue = plan.acquire(mode, |held| {
            push.resolve(held).map(|p| p.queue).map_err(Error::Pend)
        })??;
        let (source, original) = self.state.acquire(|s| {
            let bond = s.recovery_for(span)?;
            Ok::<_, Error>((bond.source, bond.route))
        })??;
        let mut work = TurnWorkspace::<
            { 5 + RecoveryWindow::TURNS + 2 * HOLDING_TURNS + pend::CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; 1 + RecoveryWindow::PINS + 3 * pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        plan.insert(&queue.0).expect("original queue");
        if let Some(prior) = original {
            plan.insert(&prior.queue.0).expect("original queue");
            prior
                .grant
                .plan_retirement(&mut plan)
                .map_err(Error::Pend)?;
        }
        source.plan(&mut plan).map_err(Error::Flat)?;
        let reservation = self
            .state
            .acquire(|s| s.address.spans.authorization(span))??
            .ok_or(Error::State)?;
        if reservation.pend_id() != reserve.pend_id() {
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
            source.validate(held).map_err(Error::Flat)?;
            reservation.check_admission(held).map_err(Error::Pend)?;
            let state = held.access(&self.state).expect("original Nest");
            let observation = state.address.spans.observe(span)?;
            if state.nest(span.0.scope())?.phase != Phase::Living
                || observation.phase != SpanPhase::Open
            {
                return Err(Error::Shut);
            }
            if !authority.admits(span.0.scope(), observation.range) {
                return Err(Error::Scope);
            }
            if state.recovery_for(span)?.route.map(|r| r.grant) != original.map(|r| r.grant) {
                return Err(Error::Busy);
            }
            let queue_state = held.access(&queue.0).expect("original queue");
            if queue_state.phase != QueuePhase::Open {
                return Err(Error::Shut);
            }
            let index = match original {
                Some(prior) if core::ptr::eq(prior.queue, queue) => prior.index,
                _ => queue_state
                    .routes
                    .iter()
                    .position(Option::is_none)
                    .ok_or(Error::Capacity)?,
            };
            if let Some(prior) = original {
                let record = held.access(&prior.queue.0).expect("original queue").routes
                    [prior.index]
                    .as_ref()
                    .ok_or(Error::Gone)?;
                if record.grant.locator() != prior.grant || record.span != span {
                    return Err(Error::Gone);
                }
                if prior.grant.pend_id() == push.pend_id() && core::ptr::eq(prior.queue, queue) {
                    return Ok(());
                }
            }
            let prepared = push
                .prepare_use(held, NestId::use_target::<FaultRoute>(span.0))
                .map_err(Error::Pend)?;
            let grant = prepared.publish(held);
            let locator = grant.locator();
            if let Some(prior) = original {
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
                grant: locator,
                index,
                closing: false,
            });
            Ok(())
        })?
    }

    /// Owner-selected withdrawal. An old settlement must name its exact registration.
    pub(in crate::basis::nest) fn remove_fault_route(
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
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        plan.insert(&route.queue.0).expect("original queue");
        route
            .grant
            .plan_retirement(&mut plan)
            .map_err(Error::Pend)?;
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
                .as_ref()
                .is_none_or(|r| r.span != span || r.grant.locator() != route.grant)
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
    pub(in crate::basis::nest::recovery) fn plan(
        &self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.queue.plan(plan)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)
    }

    /// Preflight the tail before the first request write. The callback
    /// commits only the request or retry under this same joint Turn.
    pub(in crate::basis::nest::recovery) fn deliver<'held>(
        self,
        held: &mut TurnAccess<'held>,
        commit: impl FnOnce(&mut TurnAccess<'held>) -> Result<super::FaultNotice, Error>,
    ) -> Result<super::FaultNotice, Error> {
        if self.closing {
            return Err(Error::Shut);
        }
        self.grant.check_admission(held).map_err(Error::Pend)?;
        let at = held
            .access(&self.queue.0)
            .ok_or(Error::Delivery(super::Error::Scope))?
            .tail()
            .map_err(Error::Delivery)?;
        let notice = commit(held)?;
        let queue = held.access(&self.queue.0).expect("original fault queue");
        assert!(queue.messages[at].replace(notice).is_none());
        queue.published += 1;
        Ok(notice)
    }
}
