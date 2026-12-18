//! Recovery may deliver a saved decision or end one observation.
//! It never selects or repeats a business operation.
use super::{
    self as request, Decision, DispatchError, Grant, RecallWait, Rejection, RouteAccess, Routes,
    reject_cage, reject_pend,
};
use crate::{
    basis::{
        pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
        room::{self, Occupancy, Room},
        unit::CallResult,
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};
use limen_treaty::{
    reply::{Phase, Tag, Transport},
    routing::Form,
};
use metal::processor::treaty::DispatchSet;

pub(super) fn result_for(decision: Decision, buffer: bool, body: bool) -> CallResult {
    if buffer && body {
        let tag = decision.tag();
        match decision {
            Decision::Body(body) => return CallResult::body(tag, body.words()),
            Decision::Inspected(body) => return CallResult::buffer(tag, body.words()),
            Decision::Rejected(reason) => return CallResult::buffer(tag, [reason as u64, 0]),
            Decision::Word(value) => return CallResult::buffer(tag, [value]),
            Decision::Pair(words) => {
                return CallResult::buffer(tag, words);
            }
            Decision::Done => (),
        }
    }
    CallResult::Register(decision.words(body))
}

impl Routes {
    /// Recover a committed return from the provider's retained record,
    /// or close a revoked observation. This path cannot admit business work.
    pub fn deliver_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        self.check_dispatcher(room, dispatchers)?;
        let mut probe = TurnWorkspace::<3>::new();
        let mut plan = probe.plan();
        route.plan_call(&mut plan);
        plan.include(&self.units.state);
        plan.include(&room.state);
        let (returned, observer) = plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if let (Some((call, form)), Some(decision)) = (original.initial(), original.decision())
            {
                let result = result_for(decision, form == Form::Buffer, true);
                self.deliver_return(route, room, held, call, result)?;
                Ok::<_, DispatchError>((true, None))
            } else {
                Ok((false, original.observer()))
            }
        })??;
        let Some(observer) = observer else {
            return Ok(returned);
        };

        let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        plan.include(&self.units.state);
        plan.include(&room.state);
        observer.cage.plan(&mut plan);
        let authority = match observer.holding.plan_authority(&mut plan) {
            Ok(()) => true,
            Err(pend::Error::Exhausted | pend::Error::Receiver | pend::Error::Revoked) => false,
            Err(error) => return Err(request::Error::from(error).into()),
        };
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if original.observer() != Some(observer) {
                return Ok(false);
            }
            let decision = original.decision();
            let body = if authority {
                self.observer_body(route, held, observer)
            } else {
                Err(Rejection::Denied)
            };
            let result = match (body, decision) {
                (Err(_), _) => CallResult::Register([
                    Tag::new(Transport::Denied, Phase::Unobserved).encode(),
                    0,
                    0,
                ]),
                (Ok(body), Some(decision)) => result_for(decision, observer.buffer, body),
                (Ok(_), None) => return Ok(false),
            };
            self.deliver_return(route, room, held, observer.call, result)?;
            Ok(true)
        })?
    }

    fn deliver_return(
        &self,
        route: &RouteAccess,
        room: &Room,
        held: &mut TurnAccess<'_>,
        call: Occupancy,
        result: CallResult,
    ) -> Result<(), DispatchError> {
        let (units, room) = held
            .access_pair(&self.units.state, &room.state)
            .expect("original owners");
        room.call_departed(call)?;
        let publish = units.call_recipient(call)?;
        publish(result);
        room.settle_call(call).expect("actual departed Call");
        route
            .work(held, &self.supply)
            .expect("original Route")
            .finish_return(call);
        Ok(())
    }

    /// Close only this departed return and publish Interrupted together.
    /// The provider still owes the decision, including cancellation for an
    /// admitted Wait. A separate observer keeps its own return position.
    pub fn withdraw_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        call: Occupancy,
    ) -> Result<(), DispatchError> {
        room.check_scope(self.units.scope)?;
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        route.plan_call(&mut plan);
        plan.include(&self.units.state);
        plan.include(&room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if !original.owes_return(call) {
                return Err(room::Error::Gone.into());
            }
            let (units, room) = held
                .access_pair(&self.units.state, &room.state)
                .expect("original owners");
            let publish = units.call_recipient(call)?;
            room.withdraw_call(call)?;
            publish(CallResult::Register([
                Tag::new(Transport::Interrupted, Phase::Unobserved).encode(),
                0,
                0,
            ]));
            route
                .work(held, &self.supply)
                .expect("original Route")
                .finish_return(call);
            Ok(())
        })?
    }

    fn observer_body(
        &self,
        route: &RouteAccess,
        held: &mut TurnAccess<'_>,
        observer: RecallWait,
    ) -> Result<bool, Rejection> {
        let proof = self.call_cage(held, observer.call.unit(), observer.cage)?;
        let holding = observer
            .cage
            .holding::<Grant>(held, observer.entry, Some(proof))
            .map_err(reject_cage)?;
        if holding != observer.holding {
            return Err(Rejection::Denied);
        }
        let grant = holding.resolve(held).map_err(reject_pend)?;
        if !route.matches_grant(grant) {
            return Err(Rejection::Denied);
        }
        grant
            .observation(observer.call.unit().binding(), super::ReceiptRights::STATUS)
            .map_err(|_| Rejection::Denied)
    }
}
