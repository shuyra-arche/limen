//! Source identities, conditions and admission for a resident Tock.

mod admission;
mod copy;
mod flat;
mod nest;
mod registration;
mod tick;

pub(super) use admission::Pending;
pub use copy::{QueueRegistrations, QueueSource};
use flat::FlatReceipt;
use nest::NestCondition;
pub(super) use registration::{Link, LinkLocator, Prepared};
pub use tick::TickSource;

use crate::{
    basis::{
        cell::MaintenanceObservation,
        copy::{Permit, QueueId, Rights},
        flat::{HoldingRequestId, MaintenanceRequestId},
        nest::{
            ContextPermit, Nest, ProjectionId, RecoveryAttempt, projection::ProjectionAdmission,
        },
        pend::{self, ShutBranch, ShutPermit},
        sign::{SignPermit, WaitOutcome},
        unit::{Lifecycle, UnitId, UnitPermit},
    },
    cross::HoldingSource,
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::{Error, UnitPool};

/// One condition in a direct wait. Shut conditions take priority on Arm.
/// Input order breaks ties within the same immediate outcome.
pub enum WaitSource<'a> {
    Tick(&'static dyn TickSource),
    Listen {
        tick: &'static dyn TickSource,
        permit: HoldingSource<'a, SignPermit>,
    },
    Copy {
        queue: &'static dyn QueueSource,
        id: QueueId,
        waits: &'static dyn QueueRegistrations,
        permit: HoldingSource<'a, Permit>,
    },
    /// Observe capacity for this length through a live PUSH grant.
    /// The producer still reserves through the queue after waking.
    CopyPush {
        queue: &'static dyn QueueSource,
        id: QueueId,
        waits: &'static dyn QueueRegistrations,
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

#[derive(Clone, Copy)]
pub(super) enum Source {
    Tick(&'static dyn TickSource),
    Copy {
        queue: &'static dyn QueueSource,
        id: QueueId,
        waits: &'static dyn QueueRegistrations,
        interest: CopyInterest,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
    },
    Pend(ShutBranch),
    Nest(NestCondition),
    Flat(FlatReceipt),
    Cell(MaintenanceObservation),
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

impl Source {
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Tick(a), Self::Tick(b)) => core::ptr::addr_eq(*a, *b),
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
            (Self::Nest(left), Self::Nest(right)) => left.same(right),
            (Self::Flat(left), Self::Flat(right)) => left == right,
            (Self::Cell(left), Self::Cell(right)) => left == right,
            _ => false,
        }
    }

    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self {
            Self::Tick(tick) => {
                tick.plan(plan);
            }
            Self::Copy { queue, waits, .. } => {
                queue.plan(plan);
                waits.plan(plan);
            }
            Self::Unit { units, .. } => {
                plan.insert(&units.state).expect("observed Unit pool");
            }
            Self::Pend(branch) => match branch.plan(plan) {
                Ok(()) => {}
                Err(pend::Error::Receiver) => return Err(Error::Gone),
                Err(error) => return Err(error.into()),
            },
            Self::Nest(source) => source.plan(plan),
            Self::Flat(receipt) => receipt.plan(plan),
            Self::Cell(observation) => observation.plan(plan),
        }
        Ok(())
    }

    pub(super) fn probe(
        &self,
        plan: &mut TurnPlan<'_, '_>,
        projection: &mut Option<ProjectionAdmission>,
    ) -> Result<(), Error> {
        if let Self::Nest(source) = self {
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
            Self::Tick(tick) => tick.condition(held)?,
            Self::Copy {
                queue,
                id,
                waits,
                interest,
            } => queue.condition(held, *id, waits.owner(), *interest)?,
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
            Self::Nest(source) => source.condition(held, probe)?,
            Self::Flat(receipt) => receipt.condition(held)?,
            Self::Cell(observation) => match observation.quiescent(held) {
                Some(ready) => ready.then_some(WaitOutcome::Event),
                None => Some(WaitOutcome::SourceShut),
            },
        })
    }
}
