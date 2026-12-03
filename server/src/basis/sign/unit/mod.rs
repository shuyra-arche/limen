//! Exact completion observation identities and their native wait owner.

use crate::{
    basis::pend::{Registration, UseTarget},
    metal::identity::treaty::{Generation, Slot},
};

/// Event permits a fresh INSPECT query. The terminal result remains owned by
/// the observed Unit and requires independent live authority on every query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitWaitOutcome {
    Event,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UnitWaitId {
    owner: usize,
    position: Slot,
    generation: Generation,
}

impl UnitWaitId {
    pub(crate) fn position(self) -> Slot {
        self.position
    }

    pub(crate) fn use_target(self) -> UseTarget {
        UseTarget::new::<Self>(
            self.owner,
            Generation::FIRST,
            self.position,
            self.generation,
        )
    }
}

/// The observed Unit owns this registration and retains its exact metadata
/// until the accepting observation and its Pend use are settled together.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct UnitObservation {
    pub(crate) wait: UnitWaitId,
    pub(crate) grant: Registration,
}

mod wait;
pub use wait::CompletionWait;

#[cfg(limen_target)]
pub type UnitWait = CompletionWait<crate::basis::room::Occupancy>;
