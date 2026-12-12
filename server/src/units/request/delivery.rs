//! Recovery may deliver a saved decision or end one observation.
//! It never selects or repeats a business operation.
use super::{
    self as request, Decision, Grant, RecallWait, Rejection, RouteAccess, Routes, reject_cage,
    reject_pend,
};
use crate::{
    basis::{
        pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
        room::{self, Occupancy, Room},
        unit::{self, CallResult},
    },
    utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace},
};
use limen_treaty::routing::Form;
use metal::processor::treaty::DispatchSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchError {
    Route(request::Error),
    Room(room::Error),
    Unit(unit::Error),
    Acquire(TurnAcquireError),
    WrongDispatcher,
    Sign(crate::basis::sign::GrantError),
    WaitState,
}

impl From<crate::basis::sign::WaitError> for DispatchError {
    fn from(_: crate::basis::sign::WaitError) -> Self {
        Self::WaitState
    }
}

impl From<request::Error> for DispatchError {
    fn from(error: request::Error) -> Self {
        Self::Route(error)
    }
}
impl From<room::Error> for DispatchError {
    fn from(error: room::Error) -> Self {
        Self::Room(error)
    }
}
impl From<unit::Error> for DispatchError {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}
impl From<TurnAcquireError> for DispatchError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

pub(crate) fn result_for(decision: Decision, buffer: bool, body: bool) -> CallResult {
    if buffer && body {
        match decision {
            Decision::Inspected(body) => {
                return CallResult::Buffer40 {
                    tag: 4 << 16,
                    words: body.words(),
                };
            }
            Decision::Rejected(reason) => {
                return CallResult::Buffer16 {
                    tag: 3 << 16,
                    words: [reason as u64, 0],
                };
            }
            Decision::Word(value) => {
                return CallResult::Buffer8 {
                    tag: 4 << 16,
                    words: [value],
                };
            }
            Decision::Identity(words) | Decision::Wait(words) => {
                return CallResult::Buffer16 {
                    tag: 4 << 16,
                    words,
                };
            }
            Decision::Done => (),
        }
    }
    CallResult::Register(decision.words(body))
}

impl Routes {
    /// Recover a committed return from the provider's retained record,
    /// or close a revoked observation. This path cannot admit business work.
    pub fn recover_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        self.check_dispatcher(room, dispatchers)?;
        let mut probe = TurnWorkspace::<3>::new();
        let mut plan = probe.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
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
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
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
                (Err(_), _) => CallResult::Register([3, 0, 0]),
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
        units.call_recipient(call)?.publish(result);
        room.settle_call(call).expect("actual departed Call");
        route
            .work(held, &self.supply)
            .expect("original Route")
            .finish_return(call);
        Ok(())
    }

    /// Withdraw the exact departed call's admission without cancelling its
    /// original business request or another Unit's observation.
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
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if !original
                .initial()
                .is_some_and(|(occupancy, _)| occupancy == call)
                && !original
                    .observer()
                    .is_some_and(|observer| observer.call == call)
            {
                return Err(room::Error::Gone.into());
            }
            let (units, room) = held
                .access_pair(&self.units.state, &room.state)
                .expect("original owners");
            let recipient = units.call_recipient(call)?;
            room.withdraw_call(call)?;
            recipient.publish(CallResult::Register([13, 0, 0]));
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
            .observation(observer.call.unit().binding(), 1)
            .map_err(|_| Rejection::Denied)
    }
}
