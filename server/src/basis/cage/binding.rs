//! Exact Unit bindings and their lifetime checks.

use super::{BINDINGS, CageLocator, Error, Generation, State, TurnAccess};
use crate::utils::identity::treaty::Slot;

pub(super) enum BindingPosition {
    // The last generation can still be returned. Generation::next alone
    // decides whether this vacant position can be issued again.
    Vacant(Option<Generation>),
    Bound(Generation),
}

impl BindingPosition {
    fn next_generation(&self) -> Option<Generation> {
        match self {
            Self::Vacant(previous) => Generation::next(*previous),
            Self::Bound(_) => None,
        }
    }

    pub(super) fn is_bound(&self) -> bool {
        matches!(self, Self::Bound(_))
    }

    fn matches(&self, generation: Generation) -> bool {
        matches!(self, Self::Bound(current) if *current == generation)
    }

    fn unbind(&mut self, generation: Generation) {
        assert!(self.matches(generation));
        *self = Self::Vacant(Some(generation));
    }
}

impl State {
    pub(super) fn binding_positions(&mut self) -> impl Iterator<Item = &mut BindingPosition> {
        self.positions.resident.binding_slots.iter_mut().chain(
            self.positions
                .supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.binding_slots.iter_mut()),
        )
    }

    pub(super) fn has_binding(&self, binding: BindingRef) -> bool {
        self.has_local_binding(binding.local())
    }

    pub(super) fn has_local_binding(&self, binding: LocalBinding) -> bool {
        let slot = self
            .positions
            .resident
            .binding_slots
            .get(binding.slot.index())
            .or_else(|| {
                let index = binding.slot.index().checked_sub(BINDINGS)?;
                self.positions
                    .supplied
                    .as_ref()?
                    .get()
                    .0
                    .binding_slots
                    .get(index)
            });
        slot.is_some_and(|slot| slot.matches(binding.generation))
    }
}

impl CageLocator {
    pub(crate) fn bind(self, held: &mut TurnAccess<'_>) -> Result<Binding, Error> {
        let state = self.locked(held)?;
        state.check_open()?;
        self.allocate_binding(state)
    }

    pub(super) fn allocate_binding(self, state: &mut State) -> Result<Binding, Error> {
        let mut reusable = state.positions.supplied.is_none();
        let (slot, position, generation) = state
            .binding_positions()
            .enumerate()
            .find_map(|(slot, position)| {
                if position.is_bound() {
                    reusable = true;
                }
                position
                    .next_generation()
                    .map(|generation| (slot, position, generation))
            })
            .ok_or(if reusable {
                Error::Capacity
            } else {
                Error::IdentityExhausted
            })?;
        let slot = Slot::new(slot).ok_or(Error::Capacity)?;
        *position = BindingPosition::Bound(generation);
        state.positions.bindings += 1;
        Ok(Binding(BindingRef {
            reference: self,
            local: LocalBinding { slot, generation },
        }))
    }

    pub(super) fn check_binding(self, state: &State, binding: BindingRef) -> Result<(), Error> {
        if binding.reference != self || !state.has_binding(binding) {
            return Err(Error::StaleBinding);
        }
        Ok(())
    }

    pub(super) fn source_state<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        observer: Option<BindingRef>,
    ) -> Result<&'a mut State, Error> {
        let state = self.locked(held)?;
        match observer {
            Some(binding) => self.check_binding(state, binding)?,
            None => state.check_open()?,
        }
        Ok(state)
    }
}

pub(crate) struct Binding(BindingRef);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct BindingRef {
    reference: CageLocator,
    local: LocalBinding,
}

/// Stored only inside the already validated Cage generation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct LocalBinding {
    slot: Slot,
    generation: Generation,
}

impl BindingRef {
    pub(super) fn local(self) -> LocalBinding {
        self.local
    }
}

impl Binding {
    pub(crate) fn reference(&self) -> CageLocator {
        self.0.reference
    }

    pub(crate) fn proof(&self) -> BindingRef {
        self.0
    }

    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let binding = self.0;
        let state = held
            .access(&binding.reference.storage.state)
            .expect("original bound Cage");
        assert_eq!(
            state.publication.occupied_generation(),
            Some(binding.reference.generation)
        );
        assert!(state.has_binding(binding));
        // Receipts retain this exact proof. Returning it makes their work
        // discoverable without a second queue or scanning the Unit table.
        state
            .binding_positions()
            .nth(binding.local.slot.index())
            .expect("original binding")
            .unbind(binding.local.generation);
        state.positions.bindings -= 1;
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/cage/binding.rs"]
mod tests;
