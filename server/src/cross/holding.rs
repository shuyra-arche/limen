//! Joint planning for a direct holding or a handle in an execution binding.

use crate::metal::sync::treaty::{TurnAccess, TurnPlan};

use super::cage::{CageSource, CapturedCageSource, SourceError};
use crate::basis::{
    cage::LocalHandle,
    pend::{HOLDING_AUTHORITY_TURNS, HOLDING_TURNS, HoldingAccess},
};

// A bound source can add the original Unit and Cage Turns.
pub(super) const CAGE_HOLDING_TURNS: usize = HOLDING_TURNS + 2;
pub(super) const CAGE_AUTHORITY_TURNS: usize = HOLDING_AUTHORITY_TURNS + 2;

/// A trusted source for an operation that uses a Pend. Domain admission
/// still validates the resulting permit under the same Turn.
pub struct HoldingSource<'a, Permit: 'static>(Origin<'a, Permit>);

enum Origin<'a, Permit: 'static> {
    Direct(HoldingAccess<Permit>),
    Cage(CageSource<'a>, LocalHandle),
}

impl<Permit: Copy> From<HoldingAccess<Permit>> for HoldingSource<'_, Permit> {
    fn from(holding: HoldingAccess<Permit>) -> Self {
        Self(Origin::Direct(holding))
    }
}

impl<'a, Permit: Copy> From<(CageSource<'a>, LocalHandle)> for HoldingSource<'a, Permit> {
    fn from((cage, handle): (CageSource<'a>, LocalHandle)) -> Self {
        Self(Origin::Cage(cage, handle))
    }
}

impl<'a, Permit: Copy> HoldingSource<'a, Permit> {
    pub(crate) fn discover(&self) -> Result<Admission<Permit>, SourceError> {
        let (holding, source) = match &self.0 {
            Origin::Direct(holding) => (*holding, None),
            Origin::Cage(cage, handle) => {
                let (holding, source) = cage.discover_holding(*handle)?;
                (holding, Some(source))
            }
        };
        Ok(Admission { holding, source })
    }
}

pub(crate) struct Admission<Permit: 'static> {
    holding: HoldingAccess<Permit>,
    source: Option<CapturedCageSource>,
}

impl<Permit: Copy> Admission<Permit> {
    /// Locate the candidate resource for planning. Final admission uses
    /// `holding` to revalidate the original bound Cage under the same Turn.
    pub(super) fn candidate(&self) -> HoldingAccess<Permit> {
        self.holding
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), SourceError> {
        if let Some(source) = &self.source {
            source.plan(plan);
        }
        Ok(self.holding.plan(plan)?)
    }

    /// Only the captured Cage and Unit are needed to settle a reservation.
    pub(super) fn plan_cage(&self, plan: &mut TurnPlan<'_, '_>) {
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
