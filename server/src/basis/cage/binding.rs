//! Exact Unit bindings and their lifetime checks.

use super::{BINDINGS, CageRef, Error, Generation, State, TurnAccess};

pub(super) struct BindingPosition {
    pub(super) generation: Option<Generation>,
    pub(super) active: bool,
}

impl State {
    #[cfg(limen_target)]
    pub(super) fn binding_positions(&mut self) -> impl Iterator<Item = &mut BindingPosition> {
        self.resident.binding_slots.iter_mut().chain(
            self.supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.binding_slots.iter_mut()),
        )
    }

    pub(super) fn has_binding(&self, binding: CageBindingRef) -> bool {
        let slot = self.resident.binding_slots.get(binding.slot).or_else(|| {
            let index = binding.slot.checked_sub(BINDINGS)?;
            self.supplied.as_ref()?.get().0.binding_slots.get(index)
        });
        slot.is_some_and(|slot| slot.generation == Some(binding.generation) && slot.active)
    }
}

impl CageRef {
    #[cfg(limen_target)]
    pub(crate) fn bind(self, held: &mut TurnAccess<'_>) -> Result<CageBinding, Error> {
        let state = self.locked(held)?;
        state.check_open()?;
        self.allocate_binding(state)
    }

    #[cfg(limen_target)]
    pub(super) fn allocate_binding(self, state: &mut State) -> Result<CageBinding, Error> {
        let (slot, position, generation) = state
            .binding_positions()
            .enumerate()
            .filter(|(_, position)| !position.active)
            .find_map(|(slot, position)| {
                Generation::next(position.generation).map(|generation| (slot, position, generation))
            })
            .ok_or(Error::Capacity)?;
        position.generation = Some(generation);
        position.active = true;
        state.bindings += 1;
        Ok(CageBinding(CageBindingRef {
            reference: self,
            slot,
            generation,
        }))
    }

    pub(super) fn check_binding(self, state: &State, binding: CageBindingRef) -> Result<(), Error> {
        if binding.reference != self || !state.has_binding(binding) {
            return Err(Error::StaleBinding);
        }
        Ok(())
    }

    pub(super) fn source_state<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        observer: Option<CageBindingRef>,
    ) -> Result<&'a mut State, Error> {
        let state = self.locked(held)?;
        match observer {
            Some(binding) => self.check_binding(state, binding)?,
            None => state.check_open()?,
        }
        Ok(state)
    }
}

#[cfg(limen_target)]
pub(crate) struct CageBinding(CageBindingRef);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct CageBindingRef {
    reference: CageRef,
    slot: usize,
    generation: Generation,
}

#[cfg(limen_target)]
impl CageBinding {
    pub(crate) fn reference(&self) -> CageRef {
        self.0.reference
    }

    pub(crate) fn proof(&self) -> CageBindingRef {
        self.0
    }

    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let binding = self.0;
        let state = held
            .access(&binding.reference.storage.state)
            .expect("original bound Cage");
        assert_eq!(state.generation, Some(binding.reference.generation));
        assert!(state.has_binding(binding));
        // Receipts retain this exact proof. Returning it makes their work
        // discoverable without a second queue or scanning the Unit table.
        state
            .binding_positions()
            .nth(binding.slot)
            .expect("original binding")
            .active = false;
        state.bindings -= 1;
    }
}
