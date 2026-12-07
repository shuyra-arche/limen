//! Stable discovery of the exact original holding and optional Unit binding.
use super::source::{SourceError, live_binding};
use crate::{
    basis::{
        cage::{self, CageBindingRef, CageLocator, LocalHandle},
        pend::HoldingAccess,
        unit::UnitId,
    },
    cross::continuation::UnitPool,
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

pub(super) struct BoundUnit {
    pub(super) units: &'static UnitPool,
    pub(super) unit: UnitId,
    pub(super) binding: CageBindingRef,
}

/// Exact original identity discovered under the issuing Unit's Current.
/// A later worker must still prove that this Unit and binding are live.
pub(crate) struct CapturedCageSource {
    pub(super) reference: CageLocator,
    pub(super) handle: LocalHandle,
    pub(super) unit: Option<BoundUnit>,
}

impl CapturedCageSource {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        if let Some(unit) = &self.unit {
            let _ = plan.insert(&unit.units.state);
        }
    }

    pub(crate) fn check<Permit: Copy>(
        &self,
        held: &mut TurnAccess<'_>,
        original: HoldingAccess<Permit>,
    ) -> Result<(), SourceError> {
        let origin = if let Some(unit) = &self.unit {
            let binding = live_binding(held, unit.units, unit.unit)?.proof();
            if binding != unit.binding {
                return Err(cage::Error::StaleBinding.into());
            }
            Some(binding)
        } else {
            None
        };
        if self.reference.holding(held, self.handle, origin)? != original {
            return Err(cage::Error::StaleHandle.into());
        }
        Ok(())
    }
}
