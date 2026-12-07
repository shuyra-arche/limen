//! Original production identity and its actual admission owners.

use super::{Error, Permit, QueueId, Rights};
use crate::{
    basis::{pend::HoldingAccess, unit::UnitLocator},
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

/// The trusted direct path has no Unit to recover. A bound inline producer
/// carries a weak locator of its original Unit, never a second liveness flag.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Producer {
    holding: HoldingAccess<Permit>,
    unit: Option<UnitLocator>,
}

impl Producer {
    pub(crate) fn trusted(holding: HoldingAccess<Permit>) -> Self {
        Self {
            holding,
            unit: None,
        }
    }

    pub(crate) fn bound(holding: HoldingAccess<Permit>, unit: UnitLocator) -> Self {
        Self {
            holding,
            unit: Some(unit),
        }
    }

    pub(super) fn is_bound(self) -> bool {
        self.unit.is_some()
    }

    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(unit) = self.unit {
            unit.plan(plan);
        }
        Ok(self.holding.plan(plan)?)
    }

    pub(super) fn require_live(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if let Some(unit) = self.unit {
            unit.require_live(held)?;
        }
        Ok(())
    }

    pub(super) fn check_authority(
        self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(), Error> {
        self.holding.resolve(held)?.check(id, Rights::PUSH)
    }

    pub(super) fn check(self, held: &mut TurnAccess<'_>, id: QueueId) -> Result<(), Error> {
        self.require_live(held)?;
        self.check_authority(held, id)
    }
}
