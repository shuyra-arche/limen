//! Exact Unit bindings and their lifetime checks.

use super::{BINDINGS, CageLocator, Error, Generation, State, TurnAccess};
use crate::utils::identity::treaty::{Key, Slot};

impl State {
    pub(super) fn binding_positions(&mut self) -> impl Iterator<Item = &mut Option<Generation>> {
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

    pub(super) fn has_local_binding(&self, binding: Key<()>) -> bool {
        let index = binding.slot().index();
        let generation = self
            .positions
            .resident
            .binding_slots
            .get(index)
            .or_else(|| {
                let index = index.checked_sub(BINDINGS)?;
                self.positions
                    .supplied
                    .as_ref()?
                    .get()
                    .0
                    .binding_slots
                    .get(index)
            })
            .copied()
            .flatten();
        generation == Some(binding.generation()) && self.positions.bound & (1 << index) != 0
    }
}

impl CageLocator {
    pub(crate) fn bind(self, held: &mut TurnAccess<'_>) -> Result<Binding, Error> {
        let state = self.locked(held)?;
        state.check_open()?;
        self.allocate_binding(state)
    }

    pub(super) fn allocate_binding(self, state: &mut State) -> Result<Binding, Error> {
        let bound = state.positions.bound;
        let reusable = bound != 0 || state.positions.supplied.is_none();
        let (index, position, generation) = state
            .binding_positions()
            .enumerate()
            .find_map(|(index, position)| {
                if bound & (1 << index) != 0 {
                    return None;
                }
                Generation::next(*position).map(|generation| (index, position, generation))
            })
            .ok_or(if reusable {
                Error::Capacity
            } else {
                Error::IdentityExhausted
            })?;
        let slot = Slot::new(index).ok_or(Error::Capacity)?;
        *position = Some(generation);
        state.positions.bound |= 1 << index;
        Ok(Binding(BindingRef(Key::new(self, slot, generation))))
    }

    pub(super) fn check_binding(self, state: &State, binding: BindingRef) -> Result<(), Error> {
        if binding.cage() != self || !state.has_binding(binding) {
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
pub(crate) struct BindingRef(Key<CageLocator>);

impl BindingRef {
    fn cage(self) -> CageLocator {
        self.0.scope()
    }

    /// Only the already validated original Cage can interpret this key.
    pub(super) fn local(self) -> Key<()> {
        self.0.local()
    }
}

impl Binding {
    pub(crate) fn reference(&self) -> CageLocator {
        self.0.cage()
    }

    pub(crate) fn proof(&self) -> BindingRef {
        self.0
    }

    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let original = self.reference();
        let binding = self.0;
        let state = held
            .access(&original.position.storage.state)
            .expect("original bound Cage");
        assert_eq!(
            state.publication.occupied_generation(),
            Some(original.position.generation)
        );
        assert!(state.has_binding(binding));
        // Receipts retain this exact proof. Returning it makes their work
        // discoverable without a second queue or scanning the Unit table.
        state.positions.bound &= !(1 << binding.local().slot().index());
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/cage/binding.rs"]
mod tests;
