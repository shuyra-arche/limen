//! One ordinary admission gate. A temporary holder owns the reason for
//! closure and its progress. Only that generation can choose the exit.

use super::{Error, Generation, LocalPosition};

enum State<T> {
    Open,
    Held(T),
    Shut,
}

pub(in crate::basis) enum Exit {
    Open,
    Shut,
}

pub(in crate::basis::material) struct Admission<T>(LocalPosition<State<T>>);

impl<T: Copy> Admission<T> {
    pub(super) fn new(holder: Option<T>) -> Self {
        Self(LocalPosition {
            generation: holder.as_ref().map(|_| Generation::FIRST),
            audience: (),
            state: holder.map_or(State::Open, State::Held),
        })
    }

    pub(in crate::basis::material) fn is_open(&self) -> bool {
        matches!(self.0.state, State::Open)
    }

    pub(in crate::basis::material) fn is_shut(&self) -> bool {
        matches!(self.0.state, State::Shut)
    }

    pub(super) fn hold(&mut self, holder: T) -> Result<Generation, Error> {
        if !self.is_open() {
            return Err(Error::Shut);
        }
        let generation = self.0.next_generation().ok_or(Error::Exhausted)?;
        self.0.advance(generation, State::Held(holder));
        Ok(generation)
    }

    pub(in crate::basis::material) fn current(&self) -> Option<(Generation, &T)> {
        match &self.0.state {
            State::Held(owner) => Some((self.0.generation.expect("issued admission"), owner)),
            _ => None,
        }
    }

    pub(in crate::basis::material) fn original(
        &mut self,
        generation: Generation,
    ) -> Result<&mut T, Error> {
        match &mut self.0.state {
            State::Held(owner) if self.0.generation == Some(generation) => Ok(owner),
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn finish(&mut self, generation: Generation, exit: Exit) -> Result<(), Error> {
        self.original(generation)?;
        self.0.state = match exit {
            Exit::Open => State::Open,
            Exit::Shut => State::Shut,
        };
        Ok(())
    }

    pub(super) fn shut(&mut self) -> Result<(), Error> {
        if !self.is_open() {
            return Err(Error::Shut);
        }
        self.0.state = State::Shut;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/material/admission.rs"]
mod tests;
