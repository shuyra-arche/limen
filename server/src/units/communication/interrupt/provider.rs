//! Fixed-source Interrupt 2.0 provider. The role target and route owner
//! jointly scope every operation. No wire identity contains an address.
use super::{BindingId, Error, InterruptSource, Sender};
use crate::{
    basis::{
        cage::{CageOwner, Published},
        pend::{
            self, CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, PendPool, Registration,
            role::{Class, RolePermit, Target},
        },
        room::{Occupancy, Room},
        sign::{SignPermit, Tick},
    },
    cross::{continuation::UnitPool, holding::SourceError},
    units::request::{
        self, Contract, Decision, DispatchError, Grant, Incoming, Operation, Rejection,
        RouteAccess, RouteSlot, RouteTarget, Routes, reject_cage, reject_pend,
    },
    utils::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
use core::num::NonZeroU64;
use limen_treaty::units::communication::interrupt::Operation as Call;
use metal::processor::treaty::DispatchSet;

pub struct InterruptProvider<const N: usize> {
    routes: Routes,
    source: &'static InterruptSource<N>,
    tick: &'static Tick<N>,
    observation: Published<Target>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Inputs {
    route: HoldingAccess<Grant>,
    role: HoldingAccess<RolePermit>,
    raise: Option<HoldingAccess<SignPermit>>,
}

enum Plan<const N: usize> {
    Bind,
    Close(BindingId),
    Rearm(BindingId, [Registration; 2], Sender<N>),
    Inspect(BindingId, Option<usize>),
}

impl<const N: usize> InterruptProvider<N> {
    /// The issuer dedicates the independent observation publication to this
    /// source and retains its history for the lifetime of authorized results.
    pub fn new(
        units: &'static UnitPool,
        source: &'static InterruptSource<N>,
        tick: &'static Tick<N>,
        observation: Published<Target>,
    ) -> Result<Self, request::Error> {
        Ok(Self {
            routes: Routes::new(units, Contract::Interrupt)?,
            source,
            tick,
            observation,
        })
    }
    pub fn observation_class() -> Class {
        Class::new(0x100b, 32).expect("InterruptObservation")
    }
    pub fn observation(&self) -> &Published<Target> {
        &self.observation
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

    /// Zero in the low 32 bits denotes the binding. The original program
    /// receipts start at one. Never resolve an ID against another provider.
    fn decode(
        &self,
        [word, scope]: [u64; 2],
        program: bool,
    ) -> Result<(BindingId, Option<usize>), Rejection> {
        let ordinal = word as u32;
        if scope != self.routes.supply.namespace() || program != (ordinal != 0) {
            return Err(Rejection::Stale);
        }
        let generation = NonZeroU64::new(word >> 32)
            .and_then(|x| Generation::try_from(x).ok())
            .ok_or(Rejection::Stale)?;
        Ok((
            BindingId(self.source.target(generation)),
            ordinal.checked_sub(1).map(|x| x as usize),
        ))
    }

    /// A native worker must still revalidate the exact generation at use.
    pub fn binding(&self, words: [u64; 2]) -> Option<BindingId> {
        self.decode(words, false).ok().map(|x| x.0)
    }
    pub fn programming(&self, words: [u64; 2]) -> Option<super::ProgrammingId> {
        let (binding, round) = self.decode(words, true).ok()?;
        Some(super::ProgrammingId {
            binding,
            round: round?,
        })
    }

    fn inputs(
        &self,
        held: &mut TurnAccess<'_>,
        r: Incoming,
        op: Call,
    ) -> Result<Inputs, Rejection> {
        let proof = self.routes.call_cage(held, r.call.unit(), r.cage)?;
        let route = r
            .cage
            .holding::<Grant>(held, r.entry, Some(proof))
            .map_err(reject_cage)?;
        let role = r
            .cage
            .wire_handle(held, op.role(), Some(proof))
            .map_err(reject_cage)?;
        let role = r
            .cage
            .holding::<RolePermit>(held, role, Some(proof))
            .map_err(reject_cage)?;
        let raise = if let Call::Bind(_, tick) = op {
            let local = r
                .cage
                .wire_handle(held, tick, Some(proof))
                .map_err(reject_cage)?;
            Some(
                r.cage
                    .holding::<SignPermit>(held, local, Some(proof))
                    .map_err(reject_cage)?,
            )
        } else {
            None
        };
        Ok(Inputs { route, role, raise })
    }

    fn plan(
        &self,
        op: Call,
        inputs: Inputs,
        plan: &mut crate::utils::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<Plan<N>, Rejection> {
        let source = self.source;
        inputs.route.plan_authority(plan).map_err(reject_pend)?;
        inputs.role.plan(plan).map_err(reject_pend)?;
        plan.insert(&source.state)
            .map_err(|_| Rejection::Capacity)?;
        if matches!(
            op,
            Call::InspectBinding(_, _) | Call::InspectProgramming(_, _)
        ) {
            self.observation.plan_role(plan);
            plan.insert(&source.history)
                .map_err(|_| Rejection::Capacity)?;
        } else {
            source.control.plan_role(plan)
        }
        match op {
            Call::Bind(..) => {
                inputs
                    .raise
                    .ok_or(Rejection::Denied)?
                    .plan(plan)
                    .map_err(reject_pend)?;
                source.sender.plan(plan);
                self.tick.plan(plan);
                Ok(Plan::Bind)
            }
            Call::Unbind(_, words) => {
                let (id, _) = self.decode(words, false)?;
                if let Some(sender) = source
                    .state
                    .acquire(|s| s.lookup(id).map(|(_, s)| s))
                    .map_err(|_| Rejection::Busy)?
                    .map_err(reject)?
                {
                    sender.holding.plan_release(plan).map_err(reject_pend)?;
                }
                Ok(Plan::Close(id))
            }
            Call::Rearm(_, words, _) => {
                let (id, _) = self.decode(words, false)?;
                let (keys, sender) = source.live(id).map_err(reject)?;
                source.plan_live(plan, keys, sender).map_err(reject)?;
                Ok(Plan::Rearm(id, keys, sender))
            }
            Call::InspectBinding(_, words) | Call::InspectProgramming(_, words) => {
                let (id, round) = self.decode(words, matches!(op, Call::InspectProgramming(..)))?;
                Ok(Plan::Inspect(id, round))
            }
        }
    }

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
        plan.insert(&room.state).expect("Room");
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
        let Some(pending @ (_, r)) = pending else {
            return Ok(false);
        };
        let op = match r.operation {
            Operation::Inspect => return self.routes.inspect(route, room, pending),
            Operation::Interrupt(op) => op,
            _ => return Err(request::Error::Denied.into()),
        };
        let mut plan = probe.plan();
        r.cage.plan(&mut plan);
        plan.insert(&self.routes.units.state).expect("Units");
        let inputs = plan.acquire(TurnMode::Slow, |held| self.inputs(held, r, op))?;
        // Two caller branches plus the two original binding chains. Bind
        // instead uses just three caller branches and the sender position.
        let mut work = TurnWorkspace::<{ 2 * HOLDING_TURNS + 2 * CHAIN_TURNS + 8 }>::new();
        let mut pins = [const { None }; 4 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        r.cage.plan(&mut plan);
        plan.insert(&self.routes.units.state).expect("Units");
        plan.insert(&room.state).expect("Room");
        let ready = inputs.and_then(|i| self.plan(op, i, &mut plan).map(|p| (i, p)));
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.routes.supply)?;
            if original.pending() != Some(pending) {
                return Ok(false);
            }
            let open = original.admit();
            if let Some((call, _)) = original.initial() {
                held.access(&room.state)
                    .expect("Room")
                    .call_departed(call)?;
                let _ = held
                    .access(&self.routes.units.state)
                    .expect("Units")
                    .call_recipient(call)?;
            }
            let decision = open
                .and(ready)
                .and_then(|(i, p)| {
                    self.routes.check_route(route, held, r, i.route)?;
                    if self.inputs(held, r, op)? != i {
                        return Err(Rejection::Stale);
                    }
                    self.commit(held, op, i, p)
                })
                .unwrap_or_else(Decision::Rejected);
            route
                .work(held, &self.routes.supply)
                .expect("qualified route")
                .resolve(pending, decision);
            Ok(true)
        })?
    }

    fn commit(
        &self,
        held: &mut TurnAccess<'_>,
        op: Call,
        i: Inputs,
        plan: Plan<N>,
    ) -> Result<Decision, Rejection> {
        let source = self.source;
        let identity = |generation: Generation, round: u64| {
            Decision::Identity([
                (NonZeroU64::from(generation).get() << 32) | round,
                self.routes.supply.namespace(),
            ])
        };
        if let Plan::Inspect(id, round) = plan {
            self.observation
                .role_held(held, i.role, Self::observation_class())
                .map_err(reject_cage)?;
            let state = held.access(&source.state).expect("IRQ record");
            let (phase, rows) = if let Ok((b, sender)) = state.lookup(id) {
                (if sender.is_some() { 1 } else { 2 }, b.hardware.rows)
            } else {
                let history = held
                    .access(&source.history)
                    .expect("history")
                    .as_ref()
                    .filter(|h| h.binding == id)
                    .ok_or(Rejection::Stale)?;
                (3, history.rows)
            };
            return Ok(Decision::Word(match round {
                None => phase,
                Some(n) => rows.get(n).copied().flatten().ok_or(Rejection::Stale)? as u64,
            }));
        }
        source
            .control
            .role_held(held, i.role, InterruptSource::<N>::class())
            .map_err(reject_cage)?;
        match (op, plan) {
            (Call::Bind(..), Plan::Bind) => {
                let id = source
                    .bind_held(held, i.role, self.tick, i.raise.ok_or(Rejection::Denied)?)
                    .map_err(reject)?;
                let generation = held
                    .access(&source.state)
                    .expect("IRQ record")
                    .original(id)
                    .expect("just bound")
                    .generation;
                Ok(identity(generation, 0))
            }
            (Call::Unbind(..), Plan::Close(id)) => {
                source.shut_held(held, id).map_err(reject)?;
                Ok(Decision::Done)
            }
            (Call::Rearm(_, _, round), Plan::Rearm(id, keys, sender)) => {
                let current = source.check_live(held, id, keys).map_err(reject)?;
                if sender.holding != current.holding {
                    return Err(Rejection::Stale);
                }
                let binding = held
                    .access(&source.state)
                    .expect("IRQ record")
                    .original(id)
                    .map_err(reject)?;
                let program = binding.hardware.record(id, round).map_err(reject)?;
                Ok(identity(binding.generation, program.round as u64 + 1))
            }
            _ => Err(Rejection::Unsupported),
        }
    }
}

fn reject(error: Error) -> Rejection {
    match error {
        Error::Stale => Rejection::Stale,
        Error::Shutting => Rejection::Closed,
        Error::Exhausted => Rejection::Capacity,
        Error::Occupied | Error::Pending | Error::Acquire(_) => Rejection::Busy,
        Error::Source(SourceError::Pend(error)) => reject_pend(error),
        _ => Rejection::Denied,
    }
}
