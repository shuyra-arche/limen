//! Joint planning for a direct holding or a handle in an execution binding.

use crate::metal::sync::treaty::{TurnAccess, TurnPlan};

use super::{CageSource, Error};
use crate::basis::{cage::LocalHandle, pend::HoldingAccess};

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
    pub(crate) fn discover(self) -> Result<Admission<'a, Permit>, Error> {
        let holding = match self.0 {
            Origin::Direct(holding) => holding,
            Origin::Cage(cage, handle) => cage.holding(handle)?,
        };
        Ok(Admission {
            holding,
            source: self,
        })
    }
}

pub(crate) struct Admission<'a, Permit: 'static> {
    holding: HoldingAccess<Permit>,
    source: HoldingSource<'a, Permit>,
}

impl<Permit: Copy> Admission<'_, Permit> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Origin::Cage(cage, _) = self.source.0 {
            cage.plan(plan);
        }
        Ok(self.holding.plan(plan)?)
    }

    pub(crate) fn holding(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<HoldingAccess<Permit>, Error> {
        if let Origin::Cage(cage, handle) = self.source.0 {
            cage.check_holding(held, handle, self.holding)?;
        }
        Ok(self.holding)
    }
}
