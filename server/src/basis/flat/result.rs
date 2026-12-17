//! A prepaid Flat position can lose its caller before the last registered
//! wait has returned. The owner verifies the business operation and result.
//! The position owns generation, visibility and reuse under that same Turn.

use super::Error;
use crate::utils::identity::treaty::{Generation, LocalPosition, Outcome, Use};

pub(super) struct Prepaid<P, R>(LocalPosition<Outcome<P, R, ()>, usize>);

impl<P, R> Prepaid<P, R> {
    pub(super) const EMPTY: Self = Self(LocalPosition {
        generation: None,
        audience: 0,
        state: Outcome::Vacant,
    });

    /// Only a fresh operation needs a successor. Replays and exits remain
    /// possible at the last generation.
    pub(super) fn preflight(&self) -> Result<Generation, Error> {
        if !matches!(self.0.state, Outcome::Vacant) {
            return Err(Error::Conflict);
        }
        self.0.next_generation().ok_or(Error::Exhausted)
    }

    pub(super) fn publish(&mut self, generation: Generation, work: P) {
        assert!(matches!(self.0.state, Outcome::Vacant));
        assert_eq!(self.0.audience, 0);
        self.0.advance(generation, Outcome::Pending(work));
    }

    pub(super) fn pending(&self) -> Option<(Generation, &P)> {
        let work = self.0.state.pending()?;
        Some((self.0.generation.expect("published work"), work))
    }

    pub(super) fn read(&self, generation: Generation) -> Option<Use<'_, P, R>> {
        if self.0.generation != Some(generation) {
            return None;
        }
        self.0.state.use_result()
    }

    /// The caller checked this exact pending operation under the same Turn.
    pub(super) fn work_mut(&mut self, generation: Generation) -> &mut P {
        assert_eq!(self.0.generation, Some(generation));
        let Outcome::Pending(work) = &mut self.0.state else {
            unreachable!("checked pending work")
        };
        work
    }

    pub(super) fn resolve(&mut self, generation: Generation, result: R) {
        assert_eq!(self.0.generation, Some(generation));
        self.0.state.resolve(result);
    }

    /// Cancellation closes discovery immediately. An existing waiter can
    /// still return against its original generation after seeing SourceShut.
    pub(super) fn cancel(&mut self, generation: Generation) {
        assert!(matches!(self.read(generation), Some(Use::Pending(_))));
        self.0.state = if self.0.audience == 0 {
            Outcome::Vacant
        } else {
            Outcome::Closing(())
        };
    }

    /// The owner has matched the receipt. A refused acknowledgement must
    /// leave that same result visible for retry.
    pub(super) fn acknowledge(&mut self, generation: Generation) -> Result<(), Error> {
        assert_eq!(self.0.generation, Some(generation));
        if self.0.audience != 0 {
            return Err(Error::Conflict);
        }
        assert!(self.0.state.forget(|_| None));
        Ok(())
    }

    pub(super) fn observed(&self, generation: Generation) -> Result<bool, Error> {
        Ok(matches!(
            self.read(generation).ok_or(Error::Gone)?,
            Use::Ready(_)
        ))
    }

    pub(super) fn retain(&mut self, generation: Generation) -> Result<(), Error> {
        self.read(generation).ok_or(Error::Gone)?;
        self.0.audience = self.0.audience.checked_add(1).ok_or(Error::Capacity)?;
        Ok(())
    }

    pub(super) fn release(&mut self, generation: Generation) {
        assert_eq!(self.0.generation, Some(generation));
        self.0.audience = self.0.audience.checked_sub(1).expect("registered waiter");
        if self.0.audience == 0 {
            self.0.state.finish_closing();
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/flat/result.rs"]
mod tests;
