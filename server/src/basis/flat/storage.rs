//! An original, owner-protected Flat position. The state type fixes the
//! lifetime policy. Only the Flat owner can open the underlying Turn.

use super::{FlatId, Instance, SlotRecord, Space, TurnLock, TurnPlan};

pub struct State {
    pub(super) instance: Option<Instance>,
    pub(super) slots: Space<Option<FlatId>, SlotRecord>,
}

pub struct Position<T> {
    pub(super) state: TurnLock<T>,
}

impl<T> Position<T> {
    pub(super) const fn with_state(value: T) -> Self {
        Self {
            state: TurnLock::new(value),
        }
    }

    /// Include this exact position in a pre-sized plan. Reading or
    /// changing its contents remains the responsibility of the Flat.
    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.state).expect("original Flat position");
    }
}
