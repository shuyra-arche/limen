//! Tick notifications, source observations and waits on an admitted local clock.

mod deadlines;
mod registration;
pub(crate) use registration::{LocalTable, RegistrationId, Registrations, SourceId};
mod tick;
pub(super) use tick::{DeriveSeal, FoundingSeal};
mod tock;
pub use tick::{
    GrantError, SignPermit, SignRights, Tick, TickError, TickGrants, TickId, TickOwner,
    TickPublication, TickSupply,
};
pub(crate) use tock::Member;
pub(crate) use tock::ObservationDeadline;
pub(crate) use tock::Tocks;
pub(crate) use tock::WaitError;
pub(crate) use tock::{DEADLINE_MEMBER, Decision};
pub(crate) use tock::{TockId, WaitSetId};
pub use tock::{WaitOutcome, WaitResult};

pub(crate) use deadlines::{DeadlineId, Deadlines, Failure as DeadlineFailure};
use {crate::utils::sync::treaty::TurnLock, metal::chrono::treaty::Clock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SignId(usize);

/// The preallocated Tocks and expiry order for one exact local clock.
///
/// The clock stays borrowed for the lifetime of the index. The index stores
/// integer comparisons in this one domain and retains the original waiting
/// target until its timeout has been committed.
pub struct Sign<'clock, const CAPACITY: usize, Target> {
    pub(crate) clock: &'clock Clock,
    pub(crate) deadlines: TurnLock<Deadlines<Target, CAPACITY>>,
}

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

#[cfg(test)]
#[path = "../../../tests/basis/sign/portable.rs"]
mod tests;
