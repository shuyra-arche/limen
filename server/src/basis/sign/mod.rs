//! Tick notifications, source observations and waits on an admitted local clock.

#[cfg_attr(
    not(any(limen_target, test)),
    expect(dead_code, reason = "native wait consumers are not yet portable")
)]
mod deadlines;
mod grant;
#[cfg_attr(
    not(any(limen_target, test)),
    expect(dead_code, reason = "native wait consumers are not yet portable")
)]
mod tick;
#[cfg_attr(
    not(any(limen_target, test)),
    expect(dead_code, reason = "native wait consumers are not yet portable")
)]
mod tock;
#[cfg(any(limen_target, test))]
mod unit;

#[cfg(limen_target)]
pub use unit::UnitWait;
#[cfg(any(limen_target, test))]
pub use unit::{CompletionWait, UnitWaitOutcome};
#[cfg(any(limen_target, test))]
pub(crate) use unit::{UnitObservation, UnitWaitId};

pub use grant::{GrantError, SignPermit, SignRights, TickGrants};
#[cfg(any(limen_target, test))]
pub(crate) use tick::TickArm;
pub use tick::{Tick, TickId};
#[cfg(any(limen_target, test))]
pub(crate) use tock::ObservationDeadline;
#[cfg(limen_target)]
pub(crate) use tock::{DEADLINE_MEMBER, Member};
pub(crate) use tock::{ObservationId, ObservationOwner, Tocks};
pub use tock::{TickError, TickOutcome, WaitOutcome, WaitResult};

#[cfg(any(limen_target, test))]
use crate::metal::{chrono::treaty::Clock, sync::treaty::TurnLock};
#[cfg(any(limen_target, test))]
pub(crate) use deadlines::{Deadlines, TockId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SignId(usize);

/// The preallocated Tocks and expiry order for one exact local clock.
///
/// The clock stays borrowed for the lifetime of the index. The index stores
/// integer comparisons in this one domain and retains the original waiting
/// target until its timeout has been committed.
#[cfg(any(limen_target, test))]
pub struct Sign<'clock, const CAPACITY: usize, Target> {
    pub(crate) clock: &'clock Clock,
    pub(crate) deadlines: TurnLock<Deadlines<Target, CAPACITY>>,
}

#[cfg(any(limen_target, test))]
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
