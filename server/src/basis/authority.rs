//! Joint planning for a direct holding or a handle in an execution binding.

use crate::metal::sync::treaty::{TurnAccess, TurnPlan};

use super::pend::{Error, RootHolding};
#[cfg(limen_cooperative)]
use super::{cage::LocalHandle, execution::CageSource};

/// A trusted source for an operation that uses a Pend. Domain admission
/// still validates the resulting permit under the same Turn.
pub struct HoldingSource<'a, Permit: 'static>(Origin<'a, Permit>);

enum Origin<'a, Permit: 'static> {
    Direct(RootHolding<Permit>, core::marker::PhantomData<&'a ()>),
    #[cfg(limen_cooperative)]
    Cage(CageSource<'a>, LocalHandle),
}

impl<Permit: Copy> From<RootHolding<Permit>> for HoldingSource<'_, Permit> {
    fn from(holding: RootHolding<Permit>) -> Self {
        Self(Origin::Direct(holding, core::marker::PhantomData))
    }
}

#[cfg(limen_cooperative)]
impl<'a, Permit: Copy> From<(CageSource<'a>, LocalHandle)> for HoldingSource<'a, Permit> {
    fn from((cage, handle): (CageSource<'a>, LocalHandle)) -> Self {
        Self(Origin::Cage(cage, handle))
    }
}

impl<'a, Permit: Copy> HoldingSource<'a, Permit> {
    pub(crate) fn discover(self) -> Result<Admission<'a, Permit>, Error> {
        let holding = match self.0 {
            Origin::Direct(holding, _) => holding,
            #[cfg(limen_cooperative)]
            Origin::Cage(cage, handle) => cage.holding(handle)?,
        };
        Ok(Admission {
            holding,
            #[cfg(limen_cooperative)]
            source: self,
            #[cfg(not(limen_cooperative))]
            scope: core::marker::PhantomData,
        })
    }
}

pub(crate) struct Admission<'a, Permit: 'static> {
    holding: RootHolding<Permit>,
    #[cfg(limen_cooperative)]
    source: HoldingSource<'a, Permit>,
    #[cfg(not(limen_cooperative))]
    scope: core::marker::PhantomData<&'a ()>,
}

impl<Permit: Copy> Admission<'_, Permit> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        #[cfg(limen_cooperative)]
        if let Origin::Cage(cage, _) = self.source.0 {
            cage.plan(plan);
        }
        self.holding.plan(plan)
    }

    pub(crate) fn holding(&self, _held: &mut TurnAccess<'_>) -> Result<RootHolding<Permit>, Error> {
        #[cfg(limen_cooperative)]
        if let Origin::Cage(cage, handle) = self.source.0 {
            cage.check_holding(_held, handle, self.holding)?;
        }
        Ok(self.holding)
    }
}
