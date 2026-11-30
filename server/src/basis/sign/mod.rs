//! Sign's timed waits on one admitted clock.

mod deadlines;

#[cfg(limen_cooperative)]
use crate::metal::{chrono::treaty::Clock, sync::treaty::TurnLock};
#[cfg(limen_cooperative)]
pub(crate) use deadlines::{Deadlines, TockId};

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct SignId(usize);

/// The preallocated Tocks and expiry order for one exact local clock.
///
/// The clock stays borrowed for the lifetime of the index. The index stores
/// integer comparisons in this one domain and retains the original waiting
/// target until its timeout has been committed.
#[cfg(limen_cooperative)]
pub struct Sign<'clock, const CAPACITY: usize, Target> {
    pub(crate) clock: &'clock Clock,
    pub(crate) deadlines: TurnLock<Deadlines<Target, CAPACITY>>,
}

#[cfg(limen_cooperative)]
impl<'clock, const CAPACITY: usize, Target: Copy + Eq> Sign<'clock, CAPACITY, Target> {
    pub const fn new(clock: &'clock Clock) -> Self {
        Self {
            clock,
            deadlines: TurnLock::new(Deadlines::new()),
        }
    }

    pub(crate) fn identity(&self) -> SignId {
        SignId(core::ptr::from_ref(self).addr())
    }
}
