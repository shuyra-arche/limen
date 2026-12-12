//! Original production identity and its actual admission owners.

use crate::basis::copy::{Error, Permit, ProducerId, QueueId, Rights};
use crate::{
    basis::{pend::HoldingAccess, unit::UnitLocator},
    utils::sync::treaty::{TurnAccess, TurnPlan},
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

    pub(in crate::basis::copy) fn identity(self) -> ProducerId {
        match self.unit {
            Some(unit) => ProducerId::Unit(unit.id()),
            None => ProducerId::Kernel(self.holding.pend_id()),
        }
    }

    pub(in crate::basis::copy) fn is_bound(self) -> bool {
        self.unit.is_some()
    }

    pub(in crate::basis::copy) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(unit) = self.unit {
            unit.plan(plan);
        }
        Ok(self.holding.plan(plan)?)
    }

    pub(in crate::basis::copy) fn require_live(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if let Some(unit) = self.unit {
            unit.require_live(held)?;
        }
        Ok(())
    }

    pub(in crate::basis::copy) fn check_authority(
        self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(), Error> {
        self.holding.resolve(held)?.check(id, Rights::PUSH)
    }

    pub(in crate::basis::copy) fn check(
        self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(), Error> {
        self.require_live(held)?;
        self.check_authority(held, id)
    }
}
