//! Revalidate the original holding at the protected domain commit.
use super::{SourceError, capture::CapturedCageSource};
use crate::{
    basis::pend::HoldingAccess,
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

pub(crate) struct Admission<Permit: 'static> {
    pub(super) holding: HoldingAccess<Permit>,
    pub(super) source: Option<CapturedCageSource>,
}

impl<Permit: Copy> Admission<Permit> {
    /// Capture only a weak identity for work that can outlive the caller.
    pub(in crate::cross) fn unit(
        &self,
    ) -> Result<Option<crate::basis::unit::UnitLocator>, SourceError> {
        let Some(bound) = self.source.as_ref().and_then(|source| source.unit.as_ref()) else {
            return Ok(None);
        };
        Ok(Some(bound.units.locator(bound.unit)?))
    }

    /// Locate the candidate resource for planning. Final admission uses
    /// `holding` to revalidate the original bound Cage under the same Turn.
    pub(in crate::cross) fn candidate(&self) -> HoldingAccess<Permit> {
        self.holding
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), SourceError> {
        if let Some(source) = &self.source {
            source.plan(plan);
        }
        Ok(self.holding.plan(plan)?)
    }

    /// Only the captured Cage and Unit are needed to settle a reservation.
    pub(in crate::cross) fn plan_cage(&self, plan: &mut TurnPlan<'_, '_>) {
        if let Some(source) = &self.source {
            source.plan(plan);
        }
    }

    pub(crate) fn plan_authority(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), SourceError> {
        if let Some(source) = &self.source {
            source.plan(plan);
        }
        Ok(self.holding.plan_authority(plan)?)
    }

    pub(crate) fn holding(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<HoldingAccess<Permit>, SourceError> {
        if let Some(source) = &self.source {
            source.check(held, self.holding)?;
        }
        Ok(self.holding)
    }
}
