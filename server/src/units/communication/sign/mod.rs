//! A fixed-local Sign provider for an untimed Wait on a Tick or Copy head.
mod source;
use source::{Observer, Source};

use {
    crate::{
        basis::{
            copy::{CopyWaits, Queue, QueueId},
            pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS},
            room::{Occupancy, Room},
            sign::{
                GrantError, Member, RegistrationId, Tick, TickError, Tocks, WaitError, WaitOutcome,
                WaitSetId,
            },
        },
        cross::continuation::UnitPool,
        units::request::{
            self, Admission, Contract, Decision, Grant, Operation, Rejection, RouteAccess, RouteId,
        },
        utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
    },
    metal::processor::treaty::DispatchSet,
};

use crate::units::request::{DispatchError, Routes, reject_cage, reject_pend};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct WaitTarget {
    route: RouteId,
    sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::units) struct AdmittedWait {
    target: WaitTarget,
    member: Member,
    link: RegistrationId,
}

/// Trusted publication and durable wait custody. A dispatcher need only
/// receive this provider and the exact route to service its accepted wait.
pub struct SignProvider<const N: usize, const W: usize = 1> {
    routes: Routes,
    source: Source<N, W>,
    tocks: TurnLock<Tocks<WaitTarget, W>>,
}

impl<const N: usize> SignProvider<N> {
    pub fn new(units: &'static UnitPool, tick: &'static Tick<N>) -> Result<Self, request::Error> {
        Ok(Self {
            routes: Routes::new(units, Contract::Sign)?,
            source: Source::Tick(tick),
            tocks: TurnLock::new(Tocks::new()),
        })
    }
}

impl<const N: usize, const W: usize> SignProvider<N, W> {
    /// Both Tock capacity and registration storage are prepaid. Observers
    /// wait for a published head. Only a separate Claim can own that head.
    pub fn for_pull(
        units: &'static UnitPool,
        queue: &'static Queue<N>,
        id: QueueId,
        waits: &'static CopyWaits<W>,
    ) -> Result<Self, request::Error> {
        Ok(Self {
            routes: Routes::new(units, Contract::Sign)?,
            source: Source::Pull(queue, id, waits),
            tocks: TurnLock::new(Tocks::new()),
        })
    }

    pub fn routes(&self) -> &Routes {
        &self.routes
    }

    /// Publish the actual observation and Request Admitted together.
    pub fn admit_call(
        &'static self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        let Some(pending @ (_, request)) = self.routes.pending_call(route, room, dispatchers)?
        else {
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
        plan.include(&units.state);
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
            let observer = self.source.observer(held, request.cage, word, proof)?;
            Ok::<_, Rejection>((entry, observer))
        })?;

        let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + HOLDING_TURNS + 7 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        request.cage.plan(&mut plan);
        plan.include(&units.state);
        plan.include(&room.state);
        plan.include(&self.tocks);
        self.source.plan(&mut plan);
        let inputs = inputs.and_then(|(entry, observer)| {
            entry.plan_authority(&mut plan).map_err(reject_pend)?;
            observer.plan(&mut plan).map_err(reject_pend)?;
            Ok((entry, observer))
        });
        plan.acquire(TurnMode::Slow, |held| {
            self.routes.decide(held, route, room, pending, |held| {
                let (entry, observer) = inputs?;
                let proof = self.routes.check_route(route, held, request, entry)?;
                let word = request
                    .cage
                    .wire_handle(held, source, Some(proof))
                    .map_err(reject_cage)?;
                let checked = self.source.observer(held, request.cage, word, proof)?;
                if checked != observer {
                    return Err(Rejection::Stale);
                }
                let target = WaitTarget {
                    route: route.id(),
                    sequence: pending.0,
                };
                let admission = self.arm(held, observer, target)?;
                if let Admission::Deferred(wait) = &admission {
                    assert_eq!(wait.target, target);
                }
                Ok(admission)
            })
        })?
    }

    fn arm(
        &self,
        held: &mut TurnAccess<'_>,
        observer: Observer,
        target: WaitTarget,
    ) -> Result<Admission, Rejection> {
        self.source.authorize(held, observer)?;
        if let Some(outcome) = self.source.condition(held).map_err(|_| Rejection::Stale)? {
            return Ok(Admission::Immediate(wait_decision(outcome, 0)));
        }
        let identity = WaitSetId(core::ptr::from_ref(&self.tocks).addr());
        let wait = held
            .access(&self.tocks)
            .expect("Tocks")
            .arm(identity, target)
            .map_err(reject_wait)?;
        let member = Member { wait, index: 0 };
        let prepared = self
            .source
            .reserve(held, member)
            .map_err(reject_wait)
            .and_then(|link| {
                let use_target = self.source.local(held).use_target(link);
                match observer.prepare_use(held, use_target) {
                    Ok(grant) => Ok((link, grant)),
                    Err(error) => {
                        self.source.local(held).rollback(link, member);
                        self.source.release(held);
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
        link.publish(held, member, Some(grant), |held| self.source.local(held));
        held.access(&self.tocks)
            .expect("Tocks")
            .bind_members(wait, target, 1);
        Ok(Admission::Deferred(AdmittedWait {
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
        let returned = self.routes.deliver_call(route, room, dispatchers)?;
        Ok(settled || returned)
    }

    fn admitted(&self, route: &RouteAccess) -> Result<Option<AdmittedWait>, DispatchError> {
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        route.plan_call(&mut plan);
        plan.acquire(TurnMode::Slow, |held| {
            Ok(route.work(held, &self.routes.supply)?.obligation())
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
            let grant = self.source.locate(link, member)?;
            let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
            let mut pins = [const { None }; HOLDING_PINS];
            let mut plan = work.plan_with_pins(&mut pins);
            route.plan_call(&mut plan);
            self.source.plan(&mut plan);
            plan.include(&self.tocks);
            grant
                .plan_admission(&mut plan)
                .map_err(request::Error::from)?;
            plan.acquire(TurnMode::Slow, |held| {
                let record = route.work(held, &self.routes.supply)?;
                if record.obligation() != Some(original) {
                    return Ok(false);
                }
                let withdrawn = record.caller_withdrawn();
                if self.source.local(held).linked_grant(link, member)? != Some(grant)
                    || grant.target(held).map_err(request::Error::from)? != Some(link.target())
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
                            let Some(outcome) = self.source.condition(held)? else {
                                return Ok(false);
                            };
                            (outcome, 0)
                        }
                    }
                };
                held.access(&self.tocks)
                    .expect("Tocks")
                    .select_member(member, target, outcome)?;
                self.source
                    .local(held)
                    .retire(link, member)
                    .expect("original linked use")
                    .release(held);
                self.source.release(held);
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
                    .settle(original, wait_decision(answer.outcome, detail));
                Ok(true)
            })?
        })();
        match result {
            Err(_) if self.admitted(route)? != Some(original) => Ok(false),
            result => result,
        }
    }
}

// Routed LISTEN and Interrupt RAISE use the same Tick grant contract.
impl From<GrantError> for Rejection {
    fn from(error: GrantError) -> Self {
        match error {
            GrantError::Pend(error) => reject_pend(error),
            GrantError::Cage(error) => reject_cage(error),
            GrantError::Tick(TickError::Acquire(error)) => error.into(),
            GrantError::Tick(TickError::Capacity | TickError::IdentityExhausted) => Self::Capacity,
            GrantError::Tick(TickError::Shutting) => Self::Closed,
            GrantError::Tick(TickError::Gone) => Self::Stale,
            GrantError::Rights | GrantError::Tick(TickError::Denied | TickError::State) => {
                Self::Denied
            }
        }
    }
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
    Decision::Pair([word, detail])
}

native_fixture! {
    #[path = "../../../../tests/units/communication/sign.rs"]
    mod verification;
}
