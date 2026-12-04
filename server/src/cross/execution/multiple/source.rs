//! Exact source conditions and registrations for a multi-source Tock.

use crate::{
    basis::{
        copy::{CopyWaits, Permit, Queue, QueueId, Rights},
        pend::{
            self, HoldingAccess, PreparedUse, Registration, ShutBranch, ShutObservation,
            ShutPermit, UseTarget,
        },
        room::Occupancy,
        sign::{
            Member, ObservationId, ObservationOwner, SignPermit, SignRights, Tick, Tocks,
            WaitOutcome,
        },
        unit::{Lifecycle, Observation, UnitId, UnitPermit, UnitRights},
    },
    cross::{HoldingSource, holding::Admission},
    metal::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};

use super::super::control::authorize;
use super::{Error, UnitPool};

/// One condition in a direct wait. The input order breaks immediate ties.
pub enum WaitSource<'a, const T: usize, const Q: usize, const W: usize> {
    Tick(&'static Tick<T, Occupancy>),
    Listen {
        tick: &'static Tick<T, Occupancy>,
        permit: HoldingSource<'a, SignPermit>,
    },
    Copy {
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        permit: HoldingSource<'a, Permit>,
    },
    /// Observe the exact Unit's Ended condition through a live INSPECT grant.
    /// Read the End separately through its original Unit authority.
    Unit {
        unit: UnitId,
        permit: HoldingSource<'a, UnitPermit>,
    },
    /// Observe the Shut state of the exact branch named by this grant.
    Pend {
        permit: HoldingSource<'a, ShutPermit>,
    },
}

pub(super) struct Pending<const T: usize, const Q: usize, const W: usize> {
    pub(super) source: Source<T, Q, W>,
    authority: Authority,
}

enum Authority {
    Trusted,
    Listen(Admission<SignPermit>),
    Pull(Admission<Permit>),
    Inspect(Admission<UnitPermit>),
    Observe(Admission<ShutPermit>),
}

#[derive(Clone, Copy)]
pub(super) enum Source<const T: usize, const Q: usize, const W: usize> {
    Tick(&'static Tick<T, Occupancy>),
    Copy {
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
    },
    Pend(ShutBranch),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Local {
    Source(ObservationId),
    Unit(Slot),
    Pend(Option<ShutObservation>),
}

impl Local {
    fn source(self) -> ObservationId {
        let Self::Source(id) = self else {
            unreachable!("Tick or Copy registration")
        };
        id
    }

    fn unit(self) -> Slot {
        let Self::Unit(slot) = self else {
            unreachable!("Unit registration")
        };
        slot
    }

    fn pend(self) -> ShutObservation {
        let Self::Pend(Some(observation)) = self else {
            unreachable!("published Pend registration");
        };
        observation
    }
}

pub(super) enum Granted {
    Trusted,
    Listen(HoldingAccess<SignPermit>),
    Pull(HoldingAccess<Permit>),
    Inspect(HoldingAccess<UnitPermit>),
    Observe(HoldingAccess<ShutPermit>),
}

impl Granted {
    pub(super) fn prepare(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<Option<PreparedUse>, Error> {
        Ok(match self {
            Self::Trusted => None,
            Self::Listen(holding) => Some(holding.prepare_use(held, target)?),
            Self::Pull(holding) => Some(holding.prepare_use(held, target)?),
            Self::Inspect(holding) => Some(holding.prepare_use(held, target)?),
            Self::Observe(holding) => Some(holding.prepare_use(held, target)?),
        })
    }
}

impl<const T: usize, const Q: usize, const W: usize> WaitSource<'_, T, Q, W> {
    pub(super) fn discover(&self, units: &'static UnitPool) -> Result<Pending<T, Q, W>, Error> {
        let (source, authority) = match self {
            Self::Tick(tick) => (Source::Tick(tick), Authority::Trusted),
            Self::Listen { tick, permit } => {
                (Source::Tick(tick), Authority::Listen(permit.discover()?))
            }
            Self::Copy {
                queue,
                id,
                waits,
                permit,
            } => (
                Source::Copy {
                    queue,
                    id: *id,
                    waits,
                },
                Authority::Pull(permit.discover()?),
            ),
            Self::Unit { unit, permit } => (
                Source::Unit { units, unit: *unit },
                Authority::Inspect(permit.discover()?),
            ),
            Self::Pend { permit } => {
                let authority = permit.discover()?;
                let branch = authority.candidate().shut_branch()?;
                (Source::Pend(branch), Authority::Observe(authority))
            }
        };
        Ok(Pending { source, authority })
    }
}

impl<const T: usize, const Q: usize, const W: usize> Pending<T, Q, W> {
    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan);
        match &self.authority {
            Authority::Trusted => {}
            Authority::Listen(authority) => authority.plan(plan)?,
            Authority::Pull(authority) => authority.plan(plan)?,
            Authority::Inspect(authority) => authority.plan(plan)?,
            Authority::Observe(authority) => authority.plan(plan)?,
        }
        Ok(())
    }

    pub(super) fn admit(&self, held: &mut TurnAccess<'_>) -> Result<Granted, Error> {
        Ok(match (&self.authority, self.source) {
            (Authority::Trusted, Source::Tick(tick)) => {
                held.access(&tick.state).expect("Tick").check_trusted()?;
                Granted::Trusted
            }
            (Authority::Listen(authority), Source::Tick(tick)) => {
                let holding = authority.holding(held)?;
                let permit = holding.resolve(held)?;
                held.access(&tick.state)
                    .expect("Tick")
                    .authorize(permit, SignRights::LISTEN)?;
                Granted::Listen(holding)
            }
            (Authority::Pull(authority), Source::Copy { id, .. }) => {
                let holding = authority.holding(held)?;
                holding.resolve(held)?.check(id, Rights::PULL)?;
                Granted::Pull(holding)
            }
            (Authority::Inspect(authority), Source::Unit { unit, .. }) => {
                let (subject, holding) = authorize(authority, held, UnitRights::INSPECT)?;
                if subject != unit {
                    return Err(Error::Denied);
                }
                Granted::Inspect(holding)
            }
            (Authority::Observe(authority), Source::Pend(branch)) => {
                let holding = authority.holding(held)?;
                if holding.resolve(held)?.branch() != branch {
                    return Err(Error::Denied);
                }
                Granted::Observe(holding)
            }
            _ => unreachable!("paired observation source and authority"),
        })
    }
}

impl<const T: usize, const Q: usize, const W: usize> Source<T, Q, W> {
    pub(super) fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Tick(a), Self::Tick(b)) => core::ptr::eq(a, b),
            (Self::Copy { id: a, .. }, Self::Copy { id: b, .. }) => a == b,
            (Self::Unit { unit: a, .. }, Self::Unit { unit: b, .. }) => a == b,
            (Self::Pend(a), Self::Pend(b)) => a == b,
            _ => false,
        }
    }

    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Tick(tick) => {
                plan.insert(&tick.state).expect("Tick source");
            }
            Self::Copy { queue, waits, .. } => {
                queue.plan_observation(plan);
                plan.insert(&waits.tocks).expect("Copy observation owner");
            }
            Self::Unit { units, .. } => {
                plan.insert(&units.state).expect("observed Unit pool");
            }
            Self::Pend(branch) => branch.plan(plan),
        }
    }

    pub(super) fn condition(self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error> {
        Ok(match self {
            Self::Tick(tick) => held.access(&tick.state).expect("Tick").immediate()?,
            Self::Copy { queue, id, waits } => queue.observation(held, id, waits.owner())?,
            Self::Unit { units, unit } => matches!(
                held.access(&units.state).expect("Unit").lifecycle(unit)?,
                Lifecycle::Ended(_)
            )
            .then_some(WaitOutcome::Event),
            Self::Pend(branch) => match branch.is_shut(held) {
                Ok(shut) => shut.then_some(WaitOutcome::Event),
                Err(pend::Error::Receiver) => return Err(Error::Gone),
                Err(error) => return Err(error.into()),
            },
        })
    }

    pub(super) fn reserve(self, held: &mut TurnAccess<'_>, member: Member) -> Result<Local, Error> {
        Ok(match self {
            Self::Tick(tick) => {
                let state = held.access(&tick.state).expect("Tick");
                let id = ObservationOwner::Tick(state.identity());
                Local::Source(state.tocks.link(id, member)?)
            }
            Self::Copy { id, waits, .. } => Local::Source(
                held.access(&waits.tocks)
                    .expect("Copy observation owner")
                    .link(waits.identity(id), member)?,
            ),
            // The pool lock protects this vacant position until Arm commits.
            // Duplicate source conditions have already been rejected.
            Self::Unit { units, unit } => Local::Unit(
                held.access(&units.state)
                    .expect("Unit")
                    .prepare_observation(unit)?,
            ),
            Self::Pend(branch) => {
                match branch.check_registration(held) {
                    Ok(()) => {}
                    Err(pend::Error::References) => return Err(Error::Capacity),
                    Err(error) => return Err(error.into()),
                }
                Local::Pend(None)
            }
        })
    }

    pub(super) fn prepare(
        self,
        held: &mut TurnAccess<'_>,
        id: Local,
        grant: Granted,
        tock_use: UseTarget,
    ) -> Result<Option<PreparedUse>, Error> {
        let target = match self {
            Self::Tick(tick) => held
                .access(&tick.state)
                .expect("Tick")
                .tocks
                .use_target(id.source()),
            Self::Copy { waits, .. } => held
                .access(&waits.tocks)
                .expect("Copy")
                .use_target(id.source()),
            // Accepted Unit observations are addressed by their exact member
            // of the resident Tock. A Unit can appear only once in a Tock.
            Self::Unit { .. } | Self::Pend(_) => tock_use,
        };
        grant.prepare(held, target)
    }

    pub(super) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        id: Local,
        member: Member,
        grant: Option<PreparedUse>,
    ) -> Local {
        let grant = grant.map(|grant| grant.publish(held));
        match self {
            Self::Tick(tick) => publish(
                &mut held.access(&tick.state).expect("Tick").tocks,
                id.source(),
                member,
                grant,
            ),
            Self::Copy {
                queue,
                id: queue_id,
                waits,
            } => {
                publish(
                    held.access(&waits.tocks).expect("Copy"),
                    id.source(),
                    member,
                    grant,
                );
                queue.retain_observation(held, queue_id, waits.owner());
            }
            Self::Unit { units, unit } => held
                .access(&units.state)
                .expect("Unit")
                .install_observation(
                    unit,
                    id.unit(),
                    Observation {
                        member,
                        grant: grant.expect("original INSPECT use"),
                    },
                ),
            Self::Pend(branch) => {
                return Local::Pend(Some(
                    branch.register(held, grant.expect("original Shut observation use")),
                ));
            }
        }
        id
    }

    pub(super) fn locate(self, id: Local, member: Member) -> Result<Option<Registration>, Error> {
        Ok(match self {
            Self::Tick(tick) => tick
                .state
                .acquire(|state| state.tocks.linked_grant(id.source(), member))??,
            Self::Copy { waits, .. } => waits
                .tocks
                .acquire(|state| state.linked_grant(id.source(), member))??,
            Self::Unit { units, unit } => Some(
                units
                    .state
                    .acquire(|pool| pool.unit_observation(unit, id.unit(), member))??
                    .grant,
            ),
            Self::Pend(_) => Some(id.pend().grant()),
        })
    }

    pub(super) fn check_link(
        self,
        held: &mut TurnAccess<'_>,
        id: Local,
        member: Member,
        grant: Option<Registration>,
    ) -> Result<(), Error> {
        let exact = match self {
            Self::Tick(tick) => held
                .access(&tick.state)
                .expect("Tick")
                .tocks
                .linked_grant(id.source(), member)?,
            Self::Copy { waits, .. } => held
                .access(&waits.tocks)
                .expect("Copy")
                .linked_grant(id.source(), member)?,
            Self::Unit { units, unit } => Some(
                held.access(&units.state)
                    .expect("Unit")
                    .unit_observation(unit, id.unit(), member)?
                    .grant,
            ),
            Self::Pend(branch) => {
                let observation = id.pend();
                observation.check(held, branch)?;
                Some(observation.grant())
            }
        };
        if exact != grant {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(super) fn retire(
        self,
        held: &mut TurnAccess<'_>,
        id: Local,
        member: Member,
        grant: Option<Registration>,
    ) {
        if let Self::Pend(_) = self {
            id.pend().retire(held).expect("original Shut observation");
            return;
        }
        if let Some(grant) = grant {
            grant.unregister(held).expect("original linked branch");
        }
        match self {
            Self::Unit { units, unit } => {
                held.access(&units.state).expect("Unit").remove_observation(
                    unit,
                    id.unit(),
                    Observation {
                        member,
                        grant: grant.expect("original INSPECT use"),
                    },
                )
            }
            Self::Copy {
                queue,
                id: queue_id,
                waits,
            } => {
                self.unreserve(held, id, member, true);
                queue.release_observation(held, queue_id, waits.owner());
            }
            Self::Tick(_) => self.unreserve(held, id, member, true),
            Self::Pend(_) => unreachable!("settled Pend observation"),
        }
    }

    pub(super) fn unreserve(
        self,
        held: &mut TurnAccess<'_>,
        id: Local,
        member: Member,
        published: bool,
    ) {
        match self {
            Self::Tick(tick) => {
                held.access(&tick.state)
                    .expect("Tick")
                    .tocks
                    .unlink(id.source(), member, published)
            }
            Self::Copy { waits, .. } => {
                held.access(&waits.tocks)
                    .expect("Copy")
                    .unlink(id.source(), member, published)
            }
            Self::Unit { .. } | Self::Pend(_) => {
                assert!(!published, "release the exact observation")
            }
        }
    }
}

fn publish<const N: usize>(
    local: &mut Tocks<Occupancy, N>,
    id: ObservationId,
    member: Member,
    grant: Option<Registration>,
) {
    if let Some(grant) = grant {
        local.bind_link(id, member, grant);
    }
}
