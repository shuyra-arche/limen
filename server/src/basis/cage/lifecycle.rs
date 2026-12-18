//! Exact namespace lifetime and its original close cursor.

use super::{Error, Generation, Outcome, State};

impl State {
    pub(super) fn prepare(&mut self) -> Result<Generation, Error> {
        if !self.publication.state.is_vacant() {
            return Err(Error::Installed);
        }
        let generation = self
            .publication
            .next_generation()
            .ok_or(Error::IdentityExhausted)?;
        self.publication.advance(generation, Outcome::Pending(()));
        Ok(generation)
    }

    pub(super) fn live(&self) -> Option<Generation> {
        match self.publication.state {
            Outcome::Ready(()) | Outcome::Closing(_) => self.publication.generation,
            _ => None,
        }
    }

    pub(super) fn check_open(&self) -> Result<(), Error> {
        match self.publication.state {
            Outcome::Ready(()) => Ok(()),
            Outcome::Closing(_) => Err(Error::Shutting),
            _ => Err(Error::Gone),
        }
    }

    pub(super) fn check_prepared(&self, generation: Generation) {
        assert_eq!(self.publication.generation, Some(generation));
        assert!(self.publication.state.pending().is_some());
    }

    pub(super) fn publish(&mut self, generation: Generation) {
        self.check_prepared(generation);
        self.publication.state.resolve(());
    }

    pub(super) fn cancel_prepared(&mut self, generation: Generation) {
        self.check_prepared(generation);
        self.publication.state = Outcome::Vacant;
    }

    pub(super) fn shut(&mut self) {
        if !self.publication.state.forget(|()| Some(0)) {
            assert!(self.cursor().is_ok(), "original closing Cage");
        }
    }

    pub(super) fn closing(&self) -> Option<Generation> {
        self.cursor().ok().and(self.publication.generation)
    }

    pub(super) fn cursor(&self) -> Result<usize, Error> {
        match self.publication.state {
            Outcome::Closing(cursor) => Ok(usize::from(cursor)),
            _ => Err(Error::NotShutting),
        }
    }

    pub(super) fn advance(&mut self) {
        let Outcome::Closing(cursor) = &mut self.publication.state else {
            unreachable!("original closing Cage");
        };
        *cursor += 1;
    }

    pub(super) fn retire(&mut self) {
        self.closing().expect("original closing Cage");
        self.publication.state.finish_closing();
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/cage/lifecycle.rs"]
mod tests;
