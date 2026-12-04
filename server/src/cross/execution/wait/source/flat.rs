//! Obligations held by an observer of an exact Flat request receipt.

use crate::{
    basis::{
        flat::{HoldingRequestId, MaintenanceRequestId},
        sign::WaitOutcome,
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::Error;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::cross::execution::wait) enum FlatReceipt {
    Holding(HoldingRequestId),
    Maintenance(MaintenanceRequestId),
}

impl FlatReceipt {
    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Holding(request) => request.plan(plan),
            Self::Maintenance(request) => request.plan(plan),
        }
    }

    pub(super) fn condition(self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error> {
        let ready = match self {
            Self::Holding(request) => request.observed(held)?,
            Self::Maintenance(request) => request.observed(held)?,
        };
        Ok(ready.then_some(WaitOutcome::Event))
    }

    pub(super) fn poll(self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error> {
        match self.condition(held) {
            Err(Error::Gone) => Ok(Some(WaitOutcome::SourceShut)),
            Err(Error::Busy) => Ok(None),
            result => result,
        }
    }

    pub(super) fn retain(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        match self {
            Self::Holding(request) => request.retain_observation(held)?,
            Self::Maintenance(request) => request.retain_observation(held)?,
        }
        Ok(())
    }

    pub(super) fn release(self, held: &mut TurnAccess<'_>) {
        match self {
            Self::Holding(request) => request.release_observation(held),
            Self::Maintenance(request) => request.release_observation(held),
        }
    }
}
