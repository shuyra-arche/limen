//! Live memory predicates and original request receipts on a shared Tock.

use core::ptr;

use crate::{
    basis::{
        cell::MaintenanceObservation,
        flat::{HoldingRequestId, MaintenanceRequestId},
        nest::{
            self, ContextId, Nest, NestLocator, ProjectionId, RecoveryAttempt, RecoveryDecision,
            mapping::projection::ProjectionAdmission,
        },
        pend,
        sign::WaitOutcome,
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::Error;

#[derive(Clone, Copy)]
pub(in crate::cross::execution::multiple) enum Source {
    Accessible {
        nest: &'static Nest,
        projection: ProjectionId,
        revision: u64,
    },
    Recovery {
        nest: &'static Nest,
        attempt: RecoveryAttempt,
    },
    Holding(HoldingRequestId),
    Maintenance(MaintenanceRequestId),
    Quiescent(MaintenanceObservation),
}

impl Source {
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Accessible {
                    nest,
                    projection,
                    revision,
                },
                Self::Accessible {
                    nest: right,
                    projection: observed,
                    revision: expected,
                },
            ) => ptr::eq(*nest, *right) && projection == observed && revision == expected,
            (
                Self::Recovery { nest, attempt },
                Self::Recovery {
                    nest: right,
                    attempt: other,
                },
            ) => ptr::eq(*nest, *right) && attempt == other,
            (Self::Holding(left), Self::Holding(right)) => left == right,
            (Self::Maintenance(left), Self::Maintenance(right)) => left == right,
            (Self::Quiescent(left), Self::Quiescent(right)) => left == right,
            _ => false,
        }
    }

    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Accessible { nest, .. } | Self::Recovery { nest, .. } => {
                plan.insert(&nest.state).expect("original Nest");
            }
            Self::Holding(request) => request.plan(plan),
            Self::Maintenance(request) => request.plan(plan),
            Self::Quiescent(observation) => observation.plan(plan),
        }
    }

    pub(super) fn context(&self, held: &mut TurnAccess<'_>) -> Result<ContextId, Error> {
        match self {
            Self::Accessible { projection, .. } => Ok(projection.context()),
            Self::Recovery { nest, attempt } => nest
                .observe_recovery(held, *attempt)
                .map(|(context, _)| context)
                .map_err(nest_error),
            _ => unreachable!("Context observation authority"),
        }
    }

    pub(super) fn probe(
        &self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<Option<ProjectionAdmission>, Error> {
        let Self::Accessible {
            nest, projection, ..
        } = self
        else {
            return Ok(None);
        };
        let binding = NestLocator::new(nest, projection.mapping().nest());
        match binding
            .projection_admission(*projection)
            .and_then(|admission| {
                admission.plan(plan)?;
                Ok(admission)
            }) {
            Ok(admission) => Ok(Some(admission)),
            Err(nest::Error::Gone) => Ok(None),
            Err(nest::Error::Pend(pend::Error::Receiver)) => Err(Error::Busy),
            Err(error) => Err(nest_error(error)),
        }
    }

    pub(super) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        let ready = match self {
            Self::Accessible {
                nest,
                projection,
                revision,
            } => {
                let admission = probe.ok_or(Error::Gone)?;
                let binding = NestLocator::new(nest, projection.mapping().nest());
                match admission.accessible(binding, held, *revision) {
                    Err(nest::Error::Shut) => return Ok(Some(WaitOutcome::SourceShut)),
                    result => result.map_err(nest_error)?,
                }
            }
            Self::Recovery { nest, attempt } => {
                let (_, decision) = nest.observe_recovery(held, *attempt).map_err(nest_error)?;
                decision != RecoveryDecision::Waiting
            }
            Self::Holding(request) => request.observed(held)?,
            Self::Maintenance(request) => request.observed(held)?,
            Self::Quiescent(observation) => match observation.quiescent(held) {
                Some(ready) => ready,
                None => return Ok(Some(WaitOutcome::SourceShut)),
            },
        };
        Ok(ready.then_some(WaitOutcome::Event))
    }

    /// Interpret disappearance or a transient native gate after acceptance.
    /// Admission itself still rejects a stale or busy source.
    pub(super) fn poll(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        match self.condition(held, probe) {
            Err(Error::Gone) => Ok(Some(WaitOutcome::SourceShut)),
            Err(Error::Busy) => Ok(None),
            outcome => outcome,
        }
    }

    pub(super) fn retain(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        match self {
            Self::Recovery { nest, attempt } => {
                nest.retain_recovery_observation(held, *attempt)
                    .map_err(nest_error)?;
            }
            Self::Holding(request) => request.retain_observation(held)?,
            Self::Maintenance(request) => request.retain_observation(held)?,
            Self::Accessible { .. } | Self::Quiescent(_) => {}
        }
        Ok(())
    }

    pub(super) fn release(&self, held: &mut TurnAccess<'_>) {
        match self {
            Self::Recovery { nest, attempt } => nest.release_recovery_observation(held, *attempt),
            Self::Holding(request) => request.release_observation(held),
            Self::Maintenance(request) => request.release_observation(held),
            Self::Accessible { .. } | Self::Quiescent(_) => {}
        }
    }
}

fn nest_error(error: nest::Error) -> Error {
    match error {
        nest::Error::Acquire(error) => error.into(),
        nest::Error::Gone => Error::Gone,
        nest::Error::Busy => Error::Busy,
        nest::Error::Capacity => Error::Capacity,
        other => other.into(),
    }
}
