//! The probe selects work. Only the joint Turn may publish its effect and
//! decision, or install the original obligation for later settlement.
use super::{
    Decision, DispatchError, Incoming, Operation, Rejection, RouteAccess, Routes, route::Route,
};
use crate::{
    basis::room::{Occupancy, Room},
    units::contract::Obligation,
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};
use metal::processor::treaty::DispatchSet;

pub(in crate::units) enum Admission {
    Immediate(Decision),
    Deferred(Obligation),
}

impl Operation {
    /// Only a wait can arm against a Call Park before Vacate.
    fn check_placement(
        self,
        held: &mut TurnAccess<'_>,
        room: &Room,
        call: Occupancy,
    ) -> Result<(), DispatchError> {
        let room = held
            .access(&room.state)
            .ok_or(DispatchError::WrongDispatcher)?;
        match self {
            Self::SignWait(_) => room.check_call_arm(call)?,
            Self::Submit(_) | Self::Interrupt(_) | Self::Inspect => room.call_departed(call)?,
        }
        Ok(())
    }
}

impl Route {
    fn qualify(&self, operation: Operation) -> Result<(), Rejection> {
        // A withdrawn Wait has no waiter, even if the Route also shut.
        // Independent operations still require their original authority.
        if matches!(operation, Operation::SignWait(_)) && self.caller_withdrawn() {
            return Err(Rejection::NotAdmitted);
        }
        self.admit()?;
        if operation == Operation::Inspect && !self.supports_inspect() {
            return Err(Rejection::Unsupported);
        }
        Ok(())
    }
}

impl Routes {
    pub(in crate::units) fn pending_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<Option<(u64, Incoming)>, DispatchError> {
        self.check_dispatcher(room, dispatchers)?;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        route.plan_call(&mut plan);
        plan.include(&room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            let pending = original.pending();
            if let (Some((_, request)), Some((call, _))) = (pending, original.initial()) {
                request.operation.check_placement(held, room, call)?;
            }
            Ok(pending)
        })?
    }

    /// Discovery can race withdrawal, closure or another provider worker.
    /// A stale probe has no effect. A dispatch error leaves the request
    /// pending. A business refusal is a retained decision.
    pub(in crate::units) fn decide(
        &self,
        held: &mut TurnAccess<'_>,
        route: &RouteAccess,
        room: &Room,
        pending: (u64, Incoming),
        admit: impl FnOnce(&mut TurnAccess<'_>) -> Result<Admission, Rejection>,
    ) -> Result<bool, DispatchError> {
        let original = route.work(held, &self.supply)?;
        if original.pending() != Some(pending) {
            return Ok(false);
        }
        let operation = pending.1.operation;
        let ready = original.qualify(operation);
        if let Some((call, _)) = original.initial() {
            operation.check_placement(held, room, call)?;
            let _ = held
                .access(&self.units.state)
                .ok_or(DispatchError::WrongDispatcher)?
                .call_recipient(call)?;
        }

        let result = ready.and_then(|()| admit(held));
        let original = route.work(held, &self.supply).expect("original Route");
        match result {
            Ok(Admission::Immediate(decision)) => original.resolve(pending, decision),
            Ok(Admission::Deferred(obligation)) => original.accept(pending, obligation),
            Err(reason) => original.resolve(pending, Decision::Rejected(reason)),
        }
        Ok(true)
    }
}
