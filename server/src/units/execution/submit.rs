//! Submit and the immutable decision commit under the same Turn.
use super::ExecutionProvider;
use crate::{
    basis::{
        pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess},
        room::{Occupancy, Room},
        unit::{self, UnitPermit, UnitRights},
    },
    cross::admission,
    units::request::{
        self, Decision, DispatchError, Grant, Incoming, Operation, Rejection, RouteAccess,
        reject_cage, reject_pend,
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};
use metal::processor::treaty::DispatchSet;
#[derive(Clone, Copy)]
struct Inputs {
    route: HoldingAccess<Grant>,
    subject: HoldingAccess<UnitPermit>,
}

impl ExecutionProvider {
    /// Commit at most one original effect and its immutable decision under
    /// the same Turn. A later dispatcher owns only the remaining returns.
    pub fn commit_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        self.routes.check_dispatcher(room, dispatchers)?;
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&room.state);
        let pending = plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.routes.supply)?;
            let pending = original.pending();
            if let (Some(_), Some((call, _))) = (pending, original.initial()) {
                held.access(&room.state)
                    .expect("Room")
                    .call_departed(call)?;
            }
            Ok::<_, DispatchError>(pending)
        })??;
        let Some(pending @ (_, request)) = pending else {
            return Ok(false);
        };
        let target = match request.operation {
            Operation::Inspect => return self.routes.inspect(route, room, pending),
            Operation::Submit(target) => target,
            Operation::SignWait(_) => return Err(request::Error::Denied.into()),
        };
        let inputs = self.discover_call(request, target)?;
        let mut work = TurnWorkspace::<{ 2 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.routes.units.state);
        let _ = plan.insert(&room.state);
        let inputs = inputs.and_then(|inputs| {
            inputs
                .route
                .plan_authority(&mut plan)
                .map_err(reject_pend)?;
            inputs
                .subject
                .plan_authority(&mut plan)
                .map_err(reject_pend)?;
            Ok(inputs)
        });
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.routes.supply)?;
            if original.pending() != Some(pending) {
                return Ok(false);
            }
            let initial = original.initial();
            let open = original.admit();
            let authority = open
                .and(inputs)
                .and_then(|inputs| self.admit_call(route, held, request, target, inputs));
            let (units, room) = held
                .access_pair(&self.routes.units.state, &room.state)
                .ok_or(DispatchError::WrongDispatcher)?;
            if let Some((call, _)) = initial {
                room.call_departed(call)?;
                let _ = units.call_recipient(call)?;
            }
            let decision = match authority {
                Ok(target) => match admission::submit_held(units, room, target) {
                    Ok(_) => Decision::Done,
                    Err(error) => Decision::Rejected(reject_admission(error)),
                },
                Err(error) => Decision::Rejected(error),
            };
            route
                .work(held, &self.routes.supply)
                .expect("qualified route")
                .resolve(pending, decision);
            Ok(true)
        })?
    }

    fn discover_call(
        &self,
        request: Incoming,
        target: limen_treaty::model::Handle,
    ) -> Result<Result<Inputs, Rejection>, DispatchError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.routes.units.state);
        Ok(plan.acquire(TurnMode::Slow, |held| {
            let binding = self
                .routes
                .call_cage(held, request.call.unit(), request.cage)?;
            let route = request
                .cage
                .holding::<Grant>(held, request.entry, Some(binding))
                .map_err(reject_cage)?;
            let word = request
                .cage
                .wire_handle(held, target, Some(binding))
                .map_err(reject_cage)?;
            let subject = request
                .cage
                .holding::<UnitPermit>(held, word, Some(binding))
                .map_err(reject_cage)?;
            Ok(Inputs { route, subject })
        })?)
    }

    fn admit_call(
        &self,
        owner: &RouteAccess,
        held: &mut TurnAccess<'_>,
        request: Incoming,
        target: limen_treaty::model::Handle,
        inputs: Inputs,
    ) -> Result<unit::UnitId, Rejection> {
        let binding = self
            .routes
            .check_route(owner, held, request, inputs.route)?;
        let subject = request
            .cage
            .wire_handle(held, target, Some(binding))
            .map_err(reject_cage)?;
        let subject = request
            .cage
            .holding::<UnitPermit>(held, subject, Some(binding))
            .map_err(reject_cage)?;
        if subject != inputs.subject {
            return Err(Rejection::Stale);
        }
        let permit = subject.resolve(held).map_err(reject_pend)?;
        if !permit.rights().contains(UnitRights::SUBMIT) {
            return Err(Rejection::Denied);
        }
        Ok(permit.unit())
    }
}

fn reject_admission(error: admission::Error) -> Rejection {
    match error {
        admission::Error::Capacity | admission::Error::IdentityExhausted => Rejection::Capacity,
        admission::Error::Unsupported => Rejection::Unsupported,
        admission::Error::Busy => Rejection::Busy,
        admission::Error::Gone => Rejection::Stale,
        _ => Rejection::NotAdmitted,
    }
}
