//! Source discovery and its live admission under the joint Arm Turn.

use super::{
    CopyInterest, Error, FlatReceipt, NestCondition, Prepared, QueueRegistrations, QueueSource,
    Source, TickSource, UnitPool, WaitSource,
};
use crate::{
    basis::{
        cell::MaintenanceObservation,
        copy::{Permit, QueueId},
        nest::{ContextOperation, ContextPermit, projection::ProjectionAdmission},
        pend::{self, HoldingAccess, PreparedRegistration, ShutBranch, ShutPermit, UseTarget},
        sign::{SignPermit, WaitOutcome},
        unit::{UnitId, UnitPermit, UnitRights},
    },
    cross::{execution::control::authorize, holding::Admission},
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

pub(in crate::cross::execution::wait) enum Pending {
    Tick(&'static dyn TickSource),
    Listen(&'static dyn TickSource, Admission<SignPermit>),
    Copy {
        queue: &'static dyn QueueSource,
        id: QueueId,
        waits: &'static dyn QueueRegistrations,
        interest: CopyInterest,
        authority: Admission<Permit>,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
        authority: Admission<UnitPermit>,
    },
    Pend(ShutBranch, Admission<ShutPermit>),
    Nest(NestCondition, Admission<ContextPermit>),
    Flat(FlatReceipt),
    Cell(MaintenanceObservation),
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
        earlier: impl Iterator<Item = &'a PreparedRegistration>,
        destination: &mut Option<PreparedRegistration>,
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
    earlier: impl Iterator<Item = &'a PreparedRegistration>,
    destination: &mut Option<PreparedRegistration>,
) -> Result<(), pend::Error> {
    let branch = holding.pend_id();
    let count = earlier
        .filter(|use_record| use_record.pend_id() == branch)
        .count();
    *destination = Some(
        holding
            .prepare_use_after(held, target, count)?
            .retain(held)?,
    );
    Ok(())
}

impl WaitSource<'_> {
    pub(in crate::cross::execution::wait) fn discover(
        &self,
        units: &'static UnitPool,
        destination: &mut Option<Pending>,
    ) -> Result<(), Error> {
        *destination = Some(match self {
            Self::Tick(tick) => Pending::Tick(*tick),
            Self::Listen { tick, permit } => Pending::Listen(*tick, permit.discover()?),
            Self::Copy {
                queue,
                id,
                waits,
                permit,
            } => Pending::Copy {
                queue: *queue,
                id: *id,
                waits: *waits,
                interest: CopyInterest::Pull,
                authority: permit.discover()?,
            },
            Self::CopyPush {
                queue,
                id,
                waits,
                length,
                permit,
            } => Pending::Copy {
                queue: *queue,
                id: *id,
                waits: *waits,
                interest: CopyInterest::Push(*length),
                authority: permit.discover()?,
            },
            Self::Unit { unit, permit } => Pending::Unit {
                units,
                unit: *unit,
                authority: permit.discover()?,
            },
            Self::Pend { permit } => {
                let authority = permit.discover()?;
                Pending::Pend(authority.candidate().shut_branch()?, authority)
            }
            Self::NestAccessible {
                nest,
                projection,
                revision,
                permit,
            } => Pending::Nest(
                NestCondition::Accessible {
                    nest,
                    projection: *projection,
                    revision: *revision,
                },
                permit.discover()?,
            ),
            Self::NestRecovery {
                nest,
                attempt,
                permit,
            } => Pending::Nest(
                NestCondition::Recovery {
                    nest,
                    attempt: *attempt,
                },
                permit.discover()?,
            ),
            Self::FlatHolding(request) => Pending::Flat(FlatReceipt::Holding(*request)),
            Self::FlatMaintenance(request) => Pending::Flat(FlatReceipt::Maintenance(*request)),
            Self::CellQuiescent(observation) => Pending::Cell(*observation),
        });
        Ok(())
    }
}

impl Pending {
    pub(in crate::cross::execution::wait) fn source(&self) -> Source {
        match self {
            Self::Tick(tick) | Self::Listen(tick, _) => Source::Tick(*tick),
            Self::Copy {
                queue,
                id,
                waits,
                interest,
                ..
            } => Source::Copy {
                queue: *queue,
                id: *id,
                waits: *waits,
                interest: *interest,
            },
            Self::Unit { units, unit, .. } => Source::Unit { units, unit: *unit },
            Self::Pend(branch, _) => Source::Pend(*branch),
            Self::Nest(condition, _) => Source::Nest(*condition),
            Self::Flat(receipt) => Source::Flat(*receipt),
            Self::Cell(observation) => Source::Cell(*observation),
        }
    }

    pub(in crate::cross::execution::wait) fn plan(
        &self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.source().plan(plan);
        match self {
            Self::Listen(_, authority) => authority.plan(plan)?,
            Self::Copy { authority, .. } => authority.plan(plan)?,
            Self::Unit { authority, .. } => authority.plan(plan)?,
            Self::Pend(_, authority) => authority.plan(plan)?,
            Self::Nest(_, authority) => authority.plan(plan)?,
            Self::Tick(_) | Self::Flat(_) | Self::Cell(_) => {}
        }
        Ok(())
    }

    pub(in crate::cross::execution::wait) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        self.admit(held)?;
        self.source().condition(held, probe)
    }

    pub(in crate::cross::execution::wait) fn prepare_use<'a>(
        &self,
        held: &mut TurnAccess<'_>,
        prepared: &Prepared,
        tock_use: UseTarget,
        earlier: impl Iterator<Item = &'a PreparedRegistration>,
        destination: &mut Option<PreparedRegistration>,
    ) -> Result<(), Error> {
        let grant = self.admit(held)?;
        let target = prepared.use_target(held, tock_use);
        grant.prepare(held, target, earlier, destination)
    }

    fn admit(&self, held: &mut TurnAccess<'_>) -> Result<Granted, Error> {
        Ok(match self {
            Self::Tick(tick) => {
                tick.check_trusted(held)?;
                Granted::Trusted
            }
            Self::Flat(_) | Self::Cell(_) => Granted::Trusted,
            Self::Listen(tick, authority) => {
                let holding = authority.holding(held)?;
                let permit = holding.resolve(held)?;
                tick.listen(held, permit)?;
                Granted::Listen(holding)
            }
            Self::Copy {
                authority,
                id,
                interest,
                ..
            } => {
                let holding = authority.holding(held)?;
                holding.resolve(held)?.check(*id, interest.right())?;
                Granted::Copy(holding)
            }
            Self::Unit {
                authority, unit, ..
            } => {
                let (subject, holding) = authorize(authority, held, UnitRights::INSPECT)?;
                if subject != *unit {
                    return Err(Error::Denied);
                }
                Granted::Inspect(holding)
            }
            Self::Pend(branch, authority) => {
                let holding = authority.holding(held)?;
                if holding.resolve(held)?.branch() != *branch {
                    return Err(Error::Denied);
                }
                Granted::Observe(holding)
            }
            Self::Nest(source, authority) => {
                let holding = authority.holding(held)?;
                let permit = holding.resolve(held)?;
                if !permit.rights.contains(ContextOperation::Inspect)
                    || permit.id != source.context(held)?
                {
                    return Err(Error::Denied);
                }
                Granted::Context(holding)
            }
        })
    }
}
