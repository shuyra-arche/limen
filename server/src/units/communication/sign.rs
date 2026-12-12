//! A fixed-local Sign provider for an untimed Wait on one authorized Tick.

use {
    crate::{
        basis::{
            cage::CageOwner,
            pend::{
                self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, PendPool,
            },
            room::{Occupancy, Room},
            sign::{
                Member, SignPermit, SignRights, Tick, Tocks, WaitError, WaitOutcome, WaitSetId,
            },
        },
        cross::continuation::UnitPool,
        units::request::{
            self, AdmittedWait, Contract, Decision, Grant, Operation, Rejection, RouteAccess,
            RouteSlot, WaitTarget,
        },
        utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
    },
    metal::processor::treaty::DispatchSet,
};

use crate::units::request::{DispatchError, RouteTarget, Routes, reject_cage, reject_pend};

/// Trusted publication and durable wait custody. A dispatcher need only
/// receive this provider and the exact route to service its accepted wait.
pub struct SignProvider<const N: usize> {
    routes: Routes,
    tick: &'static Tick<N>,
    tocks: TurnLock<Tocks<WaitTarget, 1>>,
}

impl<const N: usize> SignProvider<N> {
    pub fn new(units: &'static UnitPool, tick: &'static Tick<N>) -> Result<Self, request::Error> {
        Ok(Self {
            routes: Routes::new(units, Contract::Sign)?,
            tick,
            tocks: TurnLock::new(Tocks::new()),
        })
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

    /// Publish the actual observation and Request Admitted together.
    pub fn admit_call(
        &'static self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        self.routes.check_dispatcher(room, dispatchers)?;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&room.state);
        let pending = plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.routes.supply)?;
            let pending = original.pending();
            if let (Some((_, incoming)), Some((call, _))) = (pending, original.initial()) {
                let room = held.access(&room.state).expect("Room");
                match incoming.operation {
                    Operation::SignWait(_) => room.check_call_arm(call)?,
                    _ => room.call_departed(call)?,
                }
            }
            Ok::<_, DispatchError>(pending)
        })??;
        let Some(pending @ (_, request)) = pending else {
            return Ok(false);
        };
        let source = match request.operation {
            Operation::SignWait(source) => source,
            Operation::Inspect => return self.routes.inspect(route, room, pending),
            _ => return Err(request::Error::Denied.into()),
        };

        let units = self.routes.units;
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        request.cage.plan(&mut plan);
        let _ = plan.insert(&units.state);
        let inputs = plan.acquire(TurnMode::Slow, |held| {
            let proof = self
                .routes
                .call_cage(held, request.call.unit(), request.cage)?;
            let entry = request
                .cage
                .holding::<Grant>(held, request.entry, Some(proof))
                .map_err(reject_cage)?;
            let word = request
                .cage
                .wire_handle(held, source, Some(proof))
                .map_err(reject_cage)?;
            let listen = request
                .cage
                .holding::<SignPermit>(held, word, Some(proof))
                .map_err(reject_cage)?;
            Ok::<_, Rejection>((entry, listen))
        })?;

        let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + HOLDING_TURNS + 6 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        request.cage.plan(&mut plan);
        let _ = plan.insert(&units.state);
        let _ = plan.insert(&room.state);
        let _ = plan.insert(&self.tocks);
        self.tick.plan(&mut plan);
        let inputs = inputs.and_then(|(entry, listen)| {
            entry.plan_authority(&mut plan).map_err(reject_pend)?;
            listen.plan(&mut plan).map_err(reject_pend)?;
            Ok((entry, listen))
        });
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.routes.supply)?;
            if original.pending() != Some(pending) {
                return Ok(false);
            }
            let qualify = original.admit().and(inputs);
            let result = if let Some((call, _)) = original.initial() {
                held.access(&room.state)
                    .expect("Room")
                    .check_call_arm(call)?;
                let _ = held
                    .access(&units.state)
                    .expect("Unit")
                    .call_recipient(call)?;
                qualify.and_then(|(entry, listen)| {
                    let proof = self.routes.check_route(route, held, request, entry)?;
                    let word = request
                        .cage
                        .wire_handle(held, source, Some(proof))
                        .map_err(reject_cage)?;
                    let checked = request
                        .cage
                        .holding::<SignPermit>(held, word, Some(proof))
                        .map_err(reject_cage)?;
                    if checked != listen {
                        return Err(Rejection::Stale);
                    }
                    let target = WaitTarget {
                        route: route.id(),
                        sequence: pending.0,
                    };
                    self.arm(held, listen, target)
                })
            } else {
                Err(Rejection::NotAdmitted)
            };
            let original = route
                .work(held, &self.routes.supply)
                .expect("original Route");
            match result {
                Ok(Armed::Immediate(decision)) => original.resolve(pending, decision),
                Ok(Armed::Wait(wait)) => original.publish_wait(pending, wait),
                Err(reason) => original.resolve(pending, Decision::Rejected(reason)),
            }
            Ok(true)
        })?
    }

    fn arm(
        &self,
        held: &mut TurnAccess<'_>,
        listen: HoldingAccess<SignPermit>,
        target: WaitTarget,
    ) -> Result<Armed, Rejection> {
        self.tick
            .authorize_held(held, listen, Some(SignRights::LISTEN))
            .map_err(|_| Rejection::Denied)?;
        if let Some(outcome) = self
            .tick
            .condition_held(held)
            .map_err(|_| Rejection::Stale)?
        {
            return Ok(Armed::Immediate(wait_decision(outcome, 0)));
        }
        let identity = WaitSetId(core::ptr::from_ref(&self.tocks).addr());
        let wait = held
            .access(&self.tocks)
            .expect("Tocks")
            .arm(identity, target)
            .map_err(reject_wait)?;
        let member = Member { wait, index: 0 };
        let prepared = self
            .tick
            .reserve_observation(held, member)
            .map_err(reject_wait)
            .and_then(|link| {
                let use_target = self.tick.observation_table(held).use_target(link);
                match listen.prepare_use(held, use_target) {
                    Ok(grant) => Ok((link, grant)),
                    Err(error) => {
                        self.tick.observation_table(held).rollback(link, member);
                        Err(reject_pend(error))
                    }
                }
            });
        let (link, grant) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                held.access(&self.tocks)
                    .expect("Tocks")
                    .unarm(wait, target)
                    .expect("private Tock");
                return Err(error);
            }
        };
        let grant = grant.publish(held);
        self.tick
            .observation_table(held)
            .publish(link, member, Some(grant));
        held.access(&self.tocks)
            .expect("Tocks")
            .bind_members(wait, target, 1);
        Ok(Armed::Wait(AdmittedWait {
            target,
            member,
            link,
        }))
    }

    /// Service an exact admitted obligation, then deliver any original or
    /// Recall return. This never restarts admission on the caller's behalf.
    pub fn recover_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        self.routes.check_dispatcher(room, dispatchers)?;
        let settled = self.settle(route)?;
        let returned = self.routes.recover_call(route, room, dispatchers)?;
        Ok(settled || returned)
    }

    fn admitted(&self, route: &RouteAccess) -> Result<Option<AdmittedWait>, DispatchError> {
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        route.plan_call(&mut plan);
        plan.acquire(TurnMode::Slow, |held| {
            Ok(route.work(held, &self.routes.supply)?.admitted_wait())
        })?
    }

    fn settle(&self, route: &RouteAccess) -> Result<bool, DispatchError> {
        let Some(original) = self.admitted(route)? else {
            return Ok(false);
        };
        let AdmittedWait {
            target,
            member,
            link,
        } = original;
        let result = (|| {
            self.tick
                .service_grants(link, member, 1)
                .map_err(DispatchError::Sign)?;
            let grant = self
                .tick
                .locate_observation(link, member)??
                .ok_or(WaitError::Gone)?;
            let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 3 }>::new();
            let mut pins = [const { None }; HOLDING_PINS];
            let mut plan = work.plan_with_pins(&mut pins);
            route.plan_call(&mut plan);
            self.tick.plan(&mut plan);
            let _ = plan.insert(&self.tocks);
            grant
                .plan_admission(&mut plan)
                .map_err(request::Error::from)?;
            plan.acquire(TurnMode::Slow, |held| {
                let record = route.work(held, &self.routes.supply)?;
                if record.admitted_wait() != Some(original) {
                    return Ok(false);
                }
                let withdrawn = record.initial().is_none();
                if self
                    .tick
                    .observation_table(held)
                    .linked_grant(link, member)?
                    != Some(grant)
                    || !held
                        .access(&self.tocks)
                        .expect("Tocks")
                        .includes(member, target)?
                {
                    return Err(WaitError::Gone.into());
                }
                let (outcome, detail) = if withdrawn {
                    (WaitOutcome::Cancelled, 3)
                } else {
                    match grant.check_admission(held) {
                        Err(pend::Error::Revoked) => (WaitOutcome::Cancelled, 1),
                        Err(error) => return Err(request::Error::from(error).into()),
                        Ok(()) => {
                            let Some(outcome) = self
                                .tick
                                .condition_held(held)
                                .map_err(|error| DispatchError::Sign(error.into()))?
                            else {
                                return Ok(false);
                            };
                            (outcome, 0)
                        }
                    }
                };
                held.access(&self.tocks)
                    .expect("Tocks")
                    .select_member(member, target, outcome)?;
                grant.unregister(held).expect("original linked use");
                self.tick.observation_table(held).retire(link, member);
                let tocks = held.access(&self.tocks).expect("Tocks");
                tocks.release_member(member, target);
                let (answer, true) = tocks
                    .decision(member.wait, target)?
                    .expect("original winner")
                else {
                    unreachable!("original registration retired");
                };
                tocks.retire(member.wait, target).expect("original Tock");
                route
                    .work(held, &self.routes.supply)
                    .expect("original Route")
                    .resolve_wait(original, wait_decision(answer.outcome, detail));
                Ok(true)
            })?
        })();
        match result {
            Err(_) if self.admitted(route)? != Some(original) => Ok(false),
            result => result,
        }
    }
}

enum Armed {
    Immediate(Decision),
    Wait(AdmittedWait),
}

fn reject_wait(error: WaitError) -> Rejection {
    match error {
        WaitError::Capacity | WaitError::IdentityExhausted => Rejection::Capacity,
        _ => Rejection::Stale,
    }
}

fn wait_decision(outcome: WaitOutcome, detail: u64) -> Decision {
    let word = match outcome {
        WaitOutcome::Event => 1,
        WaitOutcome::SourceShut => 2,
        WaitOutcome::TimedOut => 3,
        WaitOutcome::Cancelled => 4,
    };
    Decision::Wait([word, detail])
}

native_fixture! {
    #[path = "../../../tests/units/communication/sign.rs"]
    mod verification;
}
