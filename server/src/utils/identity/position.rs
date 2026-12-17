//! Storage local to one owner. The owner supplies the lock, namespace,
//! authorization and lifetime of any use that survives this borrow.

use super::treaty::Generation;
use core::convert::Infallible;

pub(crate) struct LocalPosition<State, Audience = (), Stamp = Option<Generation>> {
    pub(crate) generation: Stamp,
    pub(crate) audience: Audience,
    pub(crate) state: State,
}

impl<S, A> LocalPosition<S, A> {
    pub(crate) fn next_generation(&self) -> Option<Generation> {
        Generation::next(self.generation)
    }
    pub(crate) fn advance(&mut self, generation: Generation, state: S) {
        assert_eq!(self.next_generation(), Some(generation));
        self.generation = Some(generation);
        self.state = state;
    }
}

impl<S> LocalPosition<S, usize> {
    /// The owner checks admission for its current work before retaining a
    /// reader. The contribution belongs to the position across local retries.
    pub(crate) fn retain(&mut self, generation: Generation) -> Option<()> {
        assert_eq!(self.generation, Some(generation));
        self.audience = self.audience.checked_add(1)?;
        Some(())
    }

    /// Return exactly one admitted reader. Only the owner can decide what
    /// to do with a closed position after the last reader leaves.
    pub(crate) fn release(&mut self, generation: Generation) -> bool {
        assert_eq!(self.generation, Some(generation));
        self.audience = self.audience.checked_sub(1).expect("retained reader");
        self.audience == 0
    }
}

/// Closed material exists only for owners with a use already in flight.
/// Synchronous readers cannot construct that state.
#[derive(Clone, Copy)]
pub(crate) enum Outcome<P, R, D = Infallible> {
    Vacant,
    Pending(P),
    Ready(R),
    Closing(D),
}

/// A scoped use cannot escape its owner's protection. Longer uses are
/// admitted and settled by their actual owner (e.g. an occupied return).
pub(crate) enum Use<'a, P, R> {
    Pending(&'a P),
    Ready(&'a R),
}

impl<P, R, D> Outcome<P, R, D> {
    pub(crate) fn pending(&self) -> Option<&P> {
        match self {
            Self::Pending(work) => Some(work),
            _ => None,
        }
    }

    pub(crate) fn use_result(&self) -> Option<Use<'_, P, R>> {
        match self {
            Self::Pending(p) => Some(Use::Pending(p)),
            Self::Ready(r) => Some(Use::Ready(r)),
            Self::Vacant | Self::Closing(_) => None,
        }
    }
    pub(crate) fn resolve(&mut self, result: R) {
        assert!(matches!(self, Self::Pending(_)));
        *self = Self::Ready(result);
    }

    /// The owner has returned the last use. Pending work or an unforgotten
    /// result remains in place even if that use was its only observer.
    pub(crate) fn finish_closing(&mut self) {
        if matches!(self, Self::Closing(_)) {
            *self = Self::Vacant;
        }
    }

    /// The caller checked authority and the exact generation. A rejected
    /// forget leaves pending work untouched. No new use sees closing data.
    pub(crate) fn forget(&mut self, drain: impl FnOnce(R) -> Option<D>) -> bool {
        if !matches!(self, Self::Ready(_)) {
            return false;
        }
        let Self::Ready(result) = core::mem::replace(self, Self::Vacant) else {
            unreachable!()
        };
        if let Some(material) = drain(result) {
            *self = Self::Closing(material)
        }
        true
    }
}
