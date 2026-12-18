//! Storage local to one owner. The owner supplies the lock, namespace,
//! authorization and lifetime of any use that survives this borrow.

use super::treaty::{Generation, Stamp};
use core::convert::Infallible;

/// A generation at a fixed, non-zero-sized position. The owner controls
/// construction and rechecks liveness. This value neither pins the position
/// nor authorizes its use. Erasing the type must not make a vtable part of
/// the identity of the original storage.
pub struct Location<S: ?Sized + 'static> {
    pub(crate) storage: &'static S,
    pub(crate) generation: Generation,
}

impl<S: ?Sized> Copy for Location<S> {}

impl<S: ?Sized> Clone for Location<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: ?Sized> PartialEq for Location<S> {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation && core::ptr::addr_eq(self.storage, other.storage)
    }
}

impl<S: ?Sized> Eq for Location<S> {}

#[derive(Eq, PartialEq)]
pub struct LocalPosition<State, Audience = (), Stamp = Option<Generation>> {
    pub(crate) generation: Stamp,
    pub(crate) audience: Audience,
    pub(crate) state: State,
}

impl<S, A, G: Stamp> LocalPosition<S, A, Option<G>> {
    pub(crate) fn next_generation(&self) -> Option<G> {
        G::next(self.generation)
    }
    /// An in-place owner can keep resident material across issues.
    pub(crate) fn issue(&mut self, generation: G) {
        assert_eq!(self.next_generation(), Some(generation));
        self.generation = Some(generation);
    }

    pub(crate) fn advance(&mut self, generation: G, state: S) {
        self.issue(generation);
        self.state = state;
    }
}

impl<P, R, D, A, G: Stamp> LocalPosition<Outcome<P, R, D>, A, Option<G>> {
    /// The latest generation remains an exhaustion barrier after
    /// retirement. It names an instance only while the position is held.
    pub(crate) fn occupied_generation(&self) -> Option<G> {
        self.generation.filter(|_| !self.state.is_vacant())
    }
}

/// The owner first validates the original position and controls admission.
/// Readers belong to that position even across local retries.
pub(crate) fn retain_reader(count: &mut usize) -> Option<()> {
    *count = count.checked_add(1)?;
    Some(())
}

/// Return one admitted reader. The owner decides what to do with a
/// closed position after the last reader leaves.
pub(crate) fn release_reader(count: &mut usize) -> bool {
    *count = count.checked_sub(1).expect("retained reader");
    *count == 0
}

/// Closed material exists only for owners with a use already in flight.
/// Synchronous readers cannot construct that state.
#[derive(Clone, Copy)]
pub enum Outcome<P, R, D = Infallible> {
    Vacant,
    Pending(P),
    Ready(R),
    Closing(D),
}

/// An occupied position is either pending or ready. An observer gets
/// only borrows scoped to the owner's protection. A material owner can
/// instead move the original values through this same choice.
pub(crate) enum Use<P, R> {
    Pending(P),
    Ready(R),
}

impl<P, R, D> Outcome<P, R, D> {
    pub(crate) fn is_vacant(&self) -> bool {
        matches!(self, Self::Vacant)
    }

    pub(crate) fn pending(&self) -> Option<&P> {
        match self {
            Self::Pending(work) => Some(work),
            _ => None,
        }
    }

    pub(crate) fn ready(&self) -> Option<&R> {
        match self {
            Self::Ready(result) => Some(result),
            _ => None,
        }
    }

    pub(crate) fn ready_mut(&mut self) -> Option<&mut R> {
        match self {
            Self::Ready(result) => Some(result),
            _ => None,
        }
    }

    /// Move only the checked phase into its owner's protected operation.
    /// The owner must restore it on refusal or publish the successor before
    /// releasing protection. A mismatched or draining position is untouched.
    pub(crate) fn take_pending(&mut self) -> Option<P> {
        self.pending()?;
        let Self::Pending(work) = core::mem::replace(self, Self::Vacant) else {
            unreachable!()
        };
        Some(work)
    }

    pub(crate) fn take_ready(&mut self) -> Option<R> {
        self.ready()?;
        let Self::Ready(result) = core::mem::replace(self, Self::Vacant) else {
            unreachable!()
        };
        Some(result)
    }

    pub(crate) fn use_result(&self) -> Option<Use<&P, &R>> {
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
        let Some(result) = self.take_ready() else {
            return false;
        };
        if let Some(material) = drain(result) {
            *self = Self::Closing(material)
        }
        true
    }
}
