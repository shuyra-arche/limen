//! InspectRoute has no business subject. It still rechecks the installed
//! route and its original caller before recording the description.
use super::{
    Decision, DispatchError, Grant, Incoming, Operation, Rejection, RouteAccess, Routes,
    reject_cage, reject_pend,
};
use crate::{
    basis::{
        pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
        room::Room,
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

impl Routes {
    pub(in crate::units) fn inspect(
        &self,
        route: &RouteAccess,
        room: &Room,
        pending: (u64, Incoming),
    ) -> Result<bool, DispatchError> {
        let (_, request) = pending;
        if request.operation != Operation::Inspect {
            return Err(super::Error::Denied.into());
        }
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.units.state);
        let entry = plan.acquire(TurnMode::Slow, |held| {
            let proof = self.call_cage(held, request.call.unit(), request.cage)?;
            request
                .cage
                .holding::<Grant>(held, request.entry, Some(proof))
                .map_err(reject_cage)
        })?;
        let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
        let entry = entry.and_then(|entry| {
            entry.plan_authority(&mut plan).map_err(reject_pend)?;
            Ok(entry)
        });
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if original.pending() != Some(pending) {
                return Ok(false);
            }
            let initial = original.initial();
            let authority = original
                .admit()
                .and(
                    original
                        .supports_inspect()
                        .then_some(())
                        .ok_or(Rejection::Unsupported),
                )
                .and(entry)
                .and_then(|entry| self.check_route(route, held, request, entry));
            if let Some((call, _)) = initial {
                let (units, room) = held
                    .access_pair(&self.units.state, &room.state)
                    .ok_or(DispatchError::WrongDispatcher)?;
                room.call_departed(call)?;
                let _ = units.call_recipient(call)?;
            }
            let decision = match authority {
                Ok(_) => Decision::Inspected(self.describe_route(route.id())),
                Err(reason) => Decision::Rejected(reason),
            };
            route
                .work(held, &self.supply)
                .expect("qualified route")
                .resolve(pending, decision);
            Ok(true)
        })?
    }
}
