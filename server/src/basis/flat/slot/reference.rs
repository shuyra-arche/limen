//! Stable lookup of the exact original SlotRecord and its planned Cell.

use super::super::{Error, TurnAccess, TurnPlan};
use super::{HeldAt, SlotRecord};
use crate::basis::cell::CellLocator;

// A HeldAt already names the original storage. It neither grants nor
// retains the Slot. Discovery and the joint Turn both recheck the key.
impl HeldAt {
    pub(in crate::basis::flat) fn discover(self) -> Result<SlotPlan, Error> {
        self.flat().storage().state.acquire(|state| {
            state.check_instance(self.flat())?;
            Ok(self.candidate(state.original(self)?.cell.reference()))
        })?
    }

    pub(in crate::basis::flat) fn candidate(self, cell: CellLocator) -> SlotPlan {
        SlotPlan { slot: self, cell }
    }

    pub(in crate::basis::flat) fn locked<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut SlotRecord, Error> {
        let state = held
            .access(&self.flat().storage().state)
            .ok_or(Error::Scope)?;
        state.check_instance(self.flat())?;
        state.original_mut(self)
    }
}

/// The proposed original Flat and Cell positions for a joint operation.
#[derive(Clone, Copy)]
pub(crate) struct SlotPlan {
    slot: HeldAt,
    cell: CellLocator,
}

impl SlotPlan {
    pub(in crate::basis::flat) fn at(self) -> HeldAt {
        self.slot
    }

    pub(in crate::basis::flat) fn reference(self) -> CellLocator {
        self.cell
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.slot.flat().storage().state);
        self.cell.slot().plan(plan);
    }

    pub(in crate::basis::flat) fn cell(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<CellLocator, Error> {
        if self.slot.locked(held)?.cell.id() != self.cell.id() {
            return Err(Error::Scope);
        }
        Ok(self.cell)
    }
}
