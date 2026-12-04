//! Bounded Room participation, Unit admission and exact execution occupancy.

mod identity;
#[cfg(any(limen_target, test))]
use identity::OccupancyId;
#[cfg(any(limen_target, test))]
pub(crate) use identity::ParticipationId;
pub use identity::{AdmissionId, FundId, Occupancy, Participation};

#[cfg(limen_target)]
mod execution;
#[cfg(any(limen_target, test))]
mod fund;
#[cfg(any(limen_target, test))]
mod participation;
#[cfg(any(limen_target, test))]
mod state;
#[cfg(any(limen_target, test))]
mod wait;

#[cfg(limen_target)]
pub use execution::Room;
#[cfg(any(limen_target, test))]
pub use fund::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};
#[cfg(any(limen_target, test))]
pub(crate) use fund::{FundedStack, Schedule};
#[cfg(any(limen_target, test))]
pub use state::{Admissions, IdleObservation, Participants};
#[cfg(any(limen_target, test))]
pub(crate) use state::{DispatchCandidate, LeaveDestination, Processors, RoomState};
#[cfg(any(limen_target, test))]
use state::{LeaveRequest, Placement};

use crate::metal::{processor::treaty::DispatchError, sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Dispatcher(DispatchError),
    Busy,
    Capacity,
    Gone,
    State,
    Unsupported,
    Budget,
    Timing,
}
