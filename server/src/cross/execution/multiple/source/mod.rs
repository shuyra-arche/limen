//! Source identities, conditions and admission for a resident Tock.

mod memory;
mod registration;

use crate::{
    basis::{
        cell::MaintenanceObservation,
        copy::{CopyWaits, Permit, Queue, QueueId, Rights},
        flat::{HoldingRequestId, MaintenanceRequestId},
        nest::{
            ContextOperation, ContextPermit, Nest, ProjectionId, RecoveryAttempt,
            mapping::projection::ProjectionAdmission,
        },
        pend::{
            self, HoldingAccess, PreparedUse, ShutBranch, ShutPermit, UseTarget,
        },
        room::Occupancy,
        sign::{SignPermit, SignRights, Tick, WaitOutcome},
        unit::{Lifecycle, UnitId, UnitPermit, UnitRights},
    },
    cross::{HoldingSource, holding::Admission},
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::super::control::authorize;
use super::{Error, UnitPool};
pub(super) use registration::{Link, Prepared};

/// One condition in a direct wait. Shut conditions take priority on Arm.
/// Input order breaks ties within the same immediate outcome.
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
    /// Observe capacity for this length through a live PUSH grant.
    /// The producer still reserves through the queue after waking.
    CopyPush {
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        length: usize,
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
    /// Observe the synchronized original revision under its live Context gates.
    NestAccessible {
        nest: &'static Nest,
        projection: ProjectionId,
        revision: u64,
        permit: HoldingSource<'a, ContextPermit>,
    },
    /// Observe a terminal decision for the exact recovery attempt.
    NestRecovery {
        nest: &'static Nest,
        attempt: RecoveryAttempt,
        permit: HoldingSource<'a, ContextPermit>,
    },
    /// Wait for the original Holding request's receipt.
    FlatHolding(HoldingRequestId),
    /// Wait for the original maintenance request's receipt.
    FlatMaintenance(MaintenanceRequestId),
    /// Check the original Cell round and its exact synchronized boundary.
    CellQuiescent(MaintenanceObservation),
}

pub(super) struct Pending<const T: usize, const Q: usize, const W: usize> {
    pub(super) source: Source<T, Q, W>,
    authority: Authority,
}

enum Authority {
    Trusted,
    Listen(Admission<SignPermit>),
    Copy(Admission<Permit>),
    Inspect(Admission<UnitPermit>),
    Observe(Admission<ShutPermit>),
    Context(Admission<ContextPermit>),
}

#[derive(Clone, Copy)]
pub(super) enum Source<const T: usize, const Q: usize, const W: usize> {
    Tick(&'static Tick<T, Occupancy>),
    Copy {
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        interest: CopyInterest,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
    },
    Pend(ShutBranch),
    Memory(memory::Source),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CopyInterest {
    Pull,
    Push(usize),
}

impl CopyInterest {
    fn right(self) -> Rights {
        match self {
            Self::Pull => Rights::PULL,
            Self::Push(_) => Rights::PUSH,
        }
    }
}

enum Granted {
    Trusted,
    Listen(HoldingAccess<SignPermit>),
    Copy(HoldingAccess<Permit>),
    Inspect(HoldingAccess<UnitPermit>),
    Observe(HoldingAccess<ShutPermit>),
    Context(HoldingAccess<ContextPermit>),
}

impl Granted {
    fn prepare<'a>(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
        earlier: impl Iterator<Item = &'a PreparedUse>,
        destination: &mut Option<PreparedUse>,
    ) -> Result<(), Error> {
        let prepare = match self {
            Self::Trusted => return Ok(()),
            Self::Listen(holding) => prepare_grant(holding, held, target, earlier, destination),
            Self::Copy(holding) => prepare_grant(holding, held, target, earlier, destination),
            Self::Inspect(holding) => prepare_grant(holding, held, target, earlier, destination),
            Self::Observe(holding) => prepare_grant(holding, held, target, earlier, destination),
            Self::Context(holding) => prepare_grant(holding, held, target, earlier, destination),
        };
        Ok(prepare?)
    }
}

fn prepare_grant<'a, Permit: Copy>(
    holding: HoldingAccess<Permit>,
    held: &mut TurnAccess<'_>,
    target: UseTarget,
    earlier: impl Iterator<Item = &'a PreparedUse>,
    destination: &mut Option<PreparedUse>,
) -> Result<(), pend::Error> {
    let branch = holding.branch_id();
    let count = earlier
        .filter(|use_record| use_record.branch_id() == branch)
        .count();
    *destination = Some(holding.prepare_use_after(held, target, count)?);
    Ok(())
}

impl<const T: usize, const Q: usize, const W: usize> WaitSource<'_, T, Q, W> {
    pub(super) fn discover(
        &self,
        units: &'static UnitPool,
        destination: &mut Option<Pending<T, Q, W>>,
    ) -> Result<(), Error> {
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
                    interest: CopyInterest::Pull,
                },
                Authority::Copy(permit.discover()?),
            ),
            Self::CopyPush {
                queue,
                id,
                waits,
                length,
                permit,
            } => (
                Source::Copy {
                    queue,
                    id: *id,
                    waits,
                    interest: CopyInterest::Push(*length),
                },
                Authority::Copy(permit.discover()?),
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
            Self::NestAccessible {
                nest,
                projection,
                revision,
                permit,
            } => (
                Source::Memory(memory::Source::Accessible {
                    nest,
                    projection: *projection,
                    revision: *revision,
                }),
                Authority::Context(permit.discover()?),
            ),
            Self::NestRecovery {
                nest,
                attempt,
                permit,
            } => (
                Source::Memory(memory::Source::Recovery {
                    nest,
                    attempt: *attempt,
                }),
                Authority::Context(permit.discover()?),
            ),
            Self::FlatHolding(request) => (
                Source::Memory(memory::Source::Holding(*request)),
                Authority::Trusted,
            ),
            Self::FlatMaintenance(request) => (
                Source::Memory(memory::Source::Maintenance(*request)),
                Authority::Trusted,
            ),
            Self::CellQuiescent(observation) => (
                Source::Memory(memory::Source::Quiescent(*observation)),
                Authority::Trusted,
            ),
        };
        *destination = Some(Pending { source, authority });
        Ok(())
    }
}

impl<const T: usize, const Q: usize, const W: usize> Pending<T, Q, W> {
    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan);
        match &self.authority {
            Authority::Trusted => {}
            Authority::Listen(authority) => authority.plan(plan)?,
            Authority::Copy(authority) => authority.plan(plan)?,
            Authority::Inspect(authority) => authority.plan(plan)?,
            Authority::Observe(authority) => authority.plan(plan)?,
            Authority::Context(authority) => authority.plan(plan)?,
        }
        Ok(())
    }

    pub(super) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        self.admit(held)?;
        self.source.condition(held, probe)
    }

    pub(super) fn prepare_use<'a>(
        &self,
        held: &mut TurnAccess<'_>,
        prepared: &Prepared<T, Q, W>,
        tock_use: UseTarget,
        earlier: impl Iterator<Item = &'a PreparedUse>,
        destination: &mut Option<PreparedUse>,
    ) -> Result<(), Error> {
        let grant = self.admit(held)?;
        let target = prepared.use_target(held, tock_use);
        grant.prepare(held, target, earlier, destination)
    }

    fn admit(&self, held: &mut TurnAccess<'_>) -> Result<Granted, Error> {
        Ok(match (&self.authority, &self.source) {
            (Authority::Trusted, Source::Tick(tick)) => {
                held.access(&tick.state).expect("Tick").check_trusted()?;
                Granted::Trusted
            }
            (Authority::Trusted, Source::Memory(_)) => Granted::Trusted,
            (Authority::Listen(authority), Source::Tick(tick)) => {
                let holding = authority.holding(held)?;
                let permit = holding.resolve(held)?;
                held.access(&tick.state)
                    .expect("Tick")
                    .authorize(permit, SignRights::LISTEN)?;
                Granted::Listen(holding)
            }
            (Authority::Copy(authority), Source::Copy { id, interest, .. }) => {
                let holding = authority.holding(held)?;
                holding.resolve(held)?.check(*id, interest.right())?;
                Granted::Copy(holding)
            }
            (Authority::Inspect(authority), Source::Unit { unit, .. }) => {
                let (subject, holding) = authorize(authority, held, UnitRights::INSPECT)?;
                if subject != *unit {
                    return Err(Error::Denied);
                }
                Granted::Inspect(holding)
            }
            (Authority::Observe(authority), Source::Pend(branch)) => {
                let holding = authority.holding(held)?;
                if holding.resolve(held)?.branch() != *branch {
                    return Err(Error::Denied);
                }
                Granted::Observe(holding)
            }
            (Authority::Context(authority), Source::Memory(source)) => {
                let holding = authority.holding(held)?;
                let permit = holding.resolve(held)?;
                if !permit.rights.contains(ContextOperation::Inspect)
                    || permit.id != source.context(held)?
                {
                    return Err(Error::Denied);
                }
                Granted::Context(holding)
            }
            _ => unreachable!("paired observation source and authority"),
        })
    }
}

impl<const T: usize, const Q: usize, const W: usize> Source<T, Q, W> {
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Tick(a), Self::Tick(b)) => core::ptr::eq(*a, *b),
            (
                Self::Copy {
                    id: a,
                    interest: left,
                    ..
                },
                Self::Copy {
                    id: b,
                    interest: right,
                    ..
                },
            ) => a == b && left == right,
            (Self::Unit { unit: a, .. }, Self::Unit { unit: b, .. }) => a == b,
            (Self::Pend(a), Self::Pend(b)) => a == b,
            (Self::Memory(left), Self::Memory(right)) => left.same(right),
            _ => false,
        }
    }

    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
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
            Self::Memory(source) => source.plan(plan),
        }
    }

    pub(super) fn probe(
        &self,
        plan: &mut TurnPlan<'_, '_>,
        projection: &mut Option<ProjectionAdmission>,
    ) -> Result<(), Error> {
        if let Self::Memory(source) = self {
            *projection = source.probe(plan)?;
        }
        Ok(())
    }

    pub(super) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        Ok(match self {
            Self::Tick(tick) => held.access(&tick.state).expect("Tick").immediate()?,
            Self::Copy {
                queue,
                id,
                waits,
                interest,
            } => match interest {
                CopyInterest::Pull => queue.observation(held, *id, waits.owner())?,
                CopyInterest::Push(length) => {
                    queue.push_observation(held, *id, waits.owner(), *length)?
                }
            },
            Self::Unit { units, unit } => matches!(
                held.access(&units.state).expect("Unit").lifecycle(*unit)?,
                Lifecycle::Ended(_)
            )
            .then_some(WaitOutcome::Event),
            Self::Pend(branch) => match branch.is_shut(held) {
                Ok(shut) => shut.then_some(WaitOutcome::Event),
                Err(pend::Error::Receiver) => return Err(Error::Gone),
                Err(error) => return Err(error.into()),
            },
            Self::Memory(source) => source.condition(held, probe)?,
        })
    }
}
