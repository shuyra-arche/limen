//! A prepaid Flat position can lose its caller before the last registered
//! wait has returned. The owner verifies the business operation and result.
//! The position owns generation, visibility and reuse under that same Turn.

use super::{Error, TurnAccess, TurnLock, TurnPlan};
use crate::utils::identity::treaty::{
    Generation, LocalPosition, Outcome, Use, release_reader, retain_reader,
};
use core::{fmt, ptr};

/// Recheck only the original result when a competing invocation can
/// remove the input during discovery. Otherwise retain the original error.
pub(super) fn replay_attempt<T>(
    mut replay: impl FnMut() -> Result<Option<T>, Error>,
    attempt: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if let Some(result) = replay()? {
        return Ok(result);
    }
    match attempt() {
        Ok(result) => Ok(result),
        Err(error) => replay().ok().flatten().ok_or(error),
    }
}

/// A single prepaid operation. The concrete pending and terminal types
/// distinguish the business protocols, even across a lost return.
pub struct Request<P, R>(pub(super) TurnLock<Prepaid<P, R>>);

impl<P, R> Request<P, R> {
    pub const fn new() -> Self {
        Self(TurnLock::new(Prepaid::EMPTY))
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.0).expect("original Flat request");
    }

    /// No effect until the caller publishes under the same Turn.
    pub(super) fn preflight(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<RequestId<P, R>, Error> {
        let position = held.access(&self.0).ok_or(Error::Scope)?;
        Ok(RequestId {
            request: self,
            generation: position.preflight()?,
        })
    }
}

impl<P, R> Default for Request<P, R> {
    fn default() -> Self {
        Self::new()
    }
}

/// Exact stable position and non-reusing generation. Copying this key
/// retains no observer and grants no ability to start a new operation.
#[derive(Clone, Copy)]
pub struct RequestId<P: 'static, R: 'static> {
    pub(super) request: &'static Request<P, R>,
    pub(super) generation: Generation,
}

impl<P, R> PartialEq for RequestId<P, R> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.request, other.request) && self.generation == other.generation
    }
}

impl<P, R> Eq for RequestId<P, R> {}

impl<P, R> fmt::Debug for RequestId<P, R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RequestId")
            .field("request", &ptr::from_ref(self.request))
            .field("generation", &self.generation)
            .finish()
    }
}

impl<P, R> RequestId<P, R> {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.request.plan(plan);
    }

    pub(super) fn position<'held>(
        &self,
        held: &'held mut TurnAccess<'_>,
    ) -> &'held mut Prepaid<P, R> {
        held.access(&self.request.0).expect("original Flat request")
    }

    pub(crate) fn observed(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        self.position(held).observed(self.generation)
    }

    pub(crate) fn retain_observation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.position(held).retain_reader(self.generation)
    }

    pub(crate) fn release_observation(self, held: &mut TurnAccess<'_>) {
        self.position(held).release_reader(self.generation);
    }
}

pub(super) type Prepaid<P, R> = LocalPosition<Outcome<P, R, ()>, usize>;

impl<P, R> Prepaid<P, R> {
    pub(super) const EMPTY: Self = Self {
        generation: None,
        audience: 0,
        state: Outcome::Vacant,
    };

    /// Only a fresh operation needs a successor. Replays and exits remain
    /// possible at the last generation.
    pub(super) fn preflight(&self) -> Result<Generation, Error> {
        if !matches!(self.state, Outcome::Vacant) {
            return Err(Error::Conflict);
        }
        self.next_generation().ok_or(Error::Exhausted)
    }

    pub(super) fn publish(&mut self, generation: Generation, work: P) {
        assert!(matches!(self.state, Outcome::Vacant));
        assert_eq!(self.audience, 0);
        self.advance(generation, Outcome::Pending(work));
    }

    pub(super) fn pending(&self) -> Option<(Generation, &P)> {
        let work = self.state.pending()?;
        Some((self.generation.expect("published work"), work))
    }

    pub(super) fn read(&self, generation: Generation) -> Option<Use<'_, P, R>> {
        if self.generation != Some(generation) {
            return None;
        }
        self.state.use_result()
    }

    /// The caller checked this exact pending operation under the same Turn.
    pub(super) fn work_mut(&mut self, generation: Generation) -> &mut P {
        assert_eq!(self.generation, Some(generation));
        let Outcome::Pending(work) = &mut self.state else {
            unreachable!("checked pending work")
        };
        work
    }

    pub(super) fn resolve(&mut self, generation: Generation, result: R) {
        assert_eq!(self.generation, Some(generation));
        self.state.resolve(result);
    }

    /// Cancellation closes discovery immediately. An existing waiter can
    /// still return against its original generation after seeing SourceShut.
    pub(super) fn cancel(&mut self, generation: Generation) {
        assert!(matches!(self.read(generation), Some(Use::Pending(_))));
        self.state = if self.audience == 0 {
            Outcome::Vacant
        } else {
            Outcome::Closing(())
        };
    }

    /// The owner has matched the receipt. A refused acknowledgement must
    /// leave that same result visible for retry.
    pub(super) fn acknowledge(&mut self, generation: Generation) -> Result<(), Error> {
        assert_eq!(self.generation, Some(generation));
        if self.audience != 0 {
            return Err(Error::Conflict);
        }
        assert!(self.state.forget(|_| None));
        Ok(())
    }

    pub(super) fn observed(&self, generation: Generation) -> Result<bool, Error> {
        Ok(matches!(
            self.read(generation).ok_or(Error::Gone)?,
            Use::Ready(_)
        ))
    }

    pub(super) fn retain_reader(&mut self, generation: Generation) -> Result<(), Error> {
        self.read(generation).ok_or(Error::Gone)?;
        retain_reader(&mut self.audience).ok_or(Error::Capacity)
    }

    pub(super) fn release_reader(&mut self, generation: Generation) {
        assert_eq!(self.generation, Some(generation));
        if release_reader(&mut self.audience) {
            self.state.finish_closing();
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/flat/result.rs"]
mod tests;
