//! Stable lookup of the exact original SlotRecord and its planned Cell.

use super::super::{Error, Flat, FlatStorage, TurnAccess, TurnPlan};
use super::{HeldAt, SlotRecord};
use crate::basis::cell::CellLocator;

/// A locator with no grant or retention of the original SlotRecord.
#[derive(Clone, Copy)]
pub(in crate::basis::flat) struct SlotLocator {
    slot: &'static FlatStorage,
    pub(in crate::basis::flat) at: HeldAt,
}

impl SlotLocator {
    pub(in crate::basis::flat) fn new(flat: &Flat, at: HeldAt) -> Self {
        Self {
            slot: flat.slot,
            at,
        }
    }

    pub(in crate::basis::flat) fn discover(self) -> Result<SlotPlan, Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.at.flat)?;
            Ok(self.candidate(state.original(self.at)?.cell.reference()))
        })?
    }

    pub(in crate::basis::flat) fn candidate(self, cell: CellLocator) -> SlotPlan {
        SlotPlan {
            holding: self,
            cell,
        }
    }

    pub(in crate::basis::flat) fn locked<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut SlotRecord, Error> {
        let state = held.access(&self.slot.state).ok_or(Error::Scope)?;
        state.check_instance(self.at.flat)?;
        state.original_mut(self.at)
    }
}

/// The proposed original Flat and Cell positions for a joint operation.
#[derive(Clone, Copy)]
pub(crate) struct SlotPlan {
    holding: SlotLocator,
    cell: CellLocator,
}

impl SlotPlan {
    pub(in crate::basis::flat) fn at(self) -> HeldAt {
        self.holding.at
    }

    pub(in crate::basis::flat) fn reference(self) -> CellLocator {
        self.cell
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.holding.slot.state);
        self.cell.slot().plan(plan);
    }

    pub(in crate::basis::flat) fn cell(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<CellLocator, Error> {
        if self.holding.locked(held)?.cell.id() != self.cell.id() {
            return Err(Error::Scope);
        }
        Ok(self.cell)
    }
}
