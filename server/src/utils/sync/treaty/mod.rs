//! Synchronization operations for ordinary protected access and observation.

use super::local::{LocalSync, protect};

mod leaf;
mod snap;
mod turn;

pub(crate) use turn::TurnScope;

pub use super::{
    leaf::{LeafError, LeafLock},
    snap::{Observation, PublishError, SnapLock, Snapshot, SnapshotBusy},
    turn::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPin, TurnPlan, TurnPlanError,
        TurnWorkspace,
    },
};

/// Supplied node capacity on the current admitted CPU.
pub fn turn_capacity() -> Option<usize> {
    let protection = protect()?;
    Some(protection.participant::<LocalSync>()?.capacity())
}

pub use super::local::Supply;
