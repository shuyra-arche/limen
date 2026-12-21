//! The original fault route and both discoverable sides of its registration.
use super::super::Bond;
use super::{Close, Push, Queue};
use crate::basis::hold::RecoveryWindow;
use crate::basis::mapping::{Error, NestId, NestReserve, NestStorage, Phase, SpanId, SpanPhase};
use crate::basis::pend::{self, HOLDING_TURNS};
use crate::basis::pend::{HoldingAccess, Registration, UseTarget};
use crate::utils::sync::treaty::{TurnAccess, TurnPlan};
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};

impl Close {
    pub fn close_route_at(
        &self,
        at: usize,
        mode: TurnMode,
    ) -> Result<(), crate::basis::mapping::Error> {
        let route = self.queue.0.acquire(|s| {
            if !s.publication.is_vacant() {
                return Err(crate::basis::mapping::Error::Busy);
            }
            s.routes
                .get(at)
                .copied()
                .ok_or(crate::basis::mapping::Error::Capacity)
        })??;
        if let Some(span) = route {
            span.nest()
                .storage()
                .settle_delivery_route(span, self.queue, at, mode)?;
        }
        Ok(())
    }
}

// The crate can carry an opaque retry admission parameterized by this
// route. Only Nest can name its module or inspect its grant.
#[derive(Clone, Copy)]
pub(crate) struct FaultRoute<G = Registration> {
    queue: &'static Queue,
    pub(in crate::basis::mapping) grant: G,
    index: usize,
    closing: bool,
}

impl Bond {
    /// Only the original Bond owns the linear use. Discovery can copy
    /// its exact locator for planning and recheck it under the joint Turn.
    pub(in crate::basis::mapping::pager) fn fault_route(&self) -> Option<FaultRoute> {
        self.route.as_ref().map(|route| FaultRoute {
            queue: route.queue,
            grant: route.grant.locator(),
            index: route.index,
            closing: route.closing,
        })
    }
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
        let (source, original, reservation) = self.state.acquire(|s| {
            let bond = s.recovery_for(span)?;
            Ok::<_, Error>((
                bond.source,
                bond.fault_route(),
                s.span_authorization(span)?.ok_or(Error::State)?,
            ))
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
            let observation = state.span_observation(span)?;
            if state.nest(span.nest())?.phase != Phase::Living
                || observation.phase != SpanPhase::Open
            {
                return Err(Error::Shut);
            }
            if !authority.admits(span.nest(), observation.range) {
                return Err(Error::Scope);
            }
            if state.recovery_for(span)?.fault_route().map(|r| r.grant) != original.map(|r| r.grant)
            {
                return Err(Error::Busy);
            }
            let queue_state = held.access(&queue.0).expect("original queue");
            if queue_state.publication.ready().is_none() {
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
                if held.access(&prior.queue.0).expect("original queue").routes[prior.index]
                    != Some(span)
                    || !prior.grant.registered(held).map_err(Error::Pend)?
                {
                    return Err(Error::Gone);
                }
                if prior.grant.pend_id() == push.pend_id() && core::ptr::eq(prior.queue, queue) {
                    return Ok(());
                }
            }
            let prepared = push
                .prepare_use(held, span.target_for::<FaultRoute>())
                .map_err(Error::Pend)?;
            let grant = prepared.publish(held);
            if let Some(prior) = original {
                let old = held
                    .access(&self.state)
                    .expect("original Nest")
                    .recovery_mut(span)
                    .expect("original span")
                    .route
                    .take()
                    .expect("original route");
                old.grant.release(held);
                held.access(&prior.queue.0).expect("original queue").routes[prior.index] = None;
            }
            held.access(&queue.0).expect("original queue").routes[index] = Some(span);
            held.access(&self.state)
                .expect("original Nest")
                .recovery_mut(span)
                .expect("checked span under the same Turn")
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
    pub(in crate::basis::mapping) fn remove_fault_route(
        &self,
        span: SpanId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let route = self
            .state
            .acquire(|s| s.recovery_for(span)?.fault_route().ok_or(Error::Gone))??;
        self.drop_fault_route(span, route, mode)
    }

    /// Independently settle the exact PUSH branch after revocation discovery.
    pub fn settle_fault_route(&self, span: SpanId, mode: TurnMode) -> Result<(), Error> {
        let route = self
            .state
            .acquire(|s| s.recovery_for(span)?.fault_route().ok_or(Error::Gone))??;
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
                .fault_route()
                .is_none_or(|r| r.grant != route.grant)
            {
                return Err(Error::Gone);
            }
            let queue_state = held.access(&route.queue.0).expect("original queue");
            if queue_state.routes[route.index] != Some(span) {
                return Err(Error::Gone);
            }
            route.grant.check_retirement(held).map_err(Error::Pend)?;
            let retired = held
                .access(&self.state)
                .expect("original Nest")
                .recovery_mut(span)?
                .route
                .take()
                .expect("checked route");
            retired.grant.release(held);
            held.access(&route.queue.0).expect("original queue").routes[route.index] = None;
            Ok(())
        })?
    }

    // Only a permanently shut queue discovers a reverse slot. It can
    // lose this route, but neither this Span nor any other Span can join
    // it again. A stale discovery must not touch a replacement queue.
    pub(super) fn settle_delivery_route(
        &self,
        span: SpanId,
        queue: &'static Queue,
        index: usize,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let route = self.state.acquire(|s| {
            s.recovery_for(span)?
                .fault_route()
                .filter(|r| core::ptr::eq(r.queue, queue) && r.index == index)
                .ok_or(Error::Gone)
        })??;
        self.drop_fault_route(span, route, mode)
    }
}
impl super::super::super::State {
    pub(in crate::basis::mapping) fn revoke_fault_route(
        &mut self,
        nest: NestId,
        target: UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(span) = SpanId::for_target::<FaultRoute>(nest, target) else {
            return Ok(false);
        };
        let route = self
            .recovery_mut(span)?
            .route
            .as_mut()
            .filter(|r| r.grant.locator() == grant)
            .ok_or(Error::Gone)?;
        route.closing = true;
        Ok(true)
    }
}
impl FaultRoute {
    pub(in crate::basis::mapping::pager) fn plan(
        &self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.queue.plan(plan)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)
    }

    /// Preflight the tail before the first request write. The callback
    /// commits only the request or retry under this same joint Turn.
    pub(in crate::basis::mapping::pager) fn deliver<'held>(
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
