//! The mutually exclusive execution positions of one exact admission.

use super::super::{Occupancy, OccupancyId};
use super::{park::Park, ready::Ready};
use crate::basis::sign::{DeadlineId, TockId};

#[derive(Clone, Copy)]
pub(crate) enum LeaveDestination {
    Ready,
    Wait(DeadlineId),
    Observe(TockId),
    Release,
}

#[derive(Clone, Copy)]
pub(in crate::basis::room) enum LeaveRequest {
    Ready(OccupancyId),
    Wait { park: Park, next: OccupancyId },
    End,
    Release,
}

#[derive(Clone, Copy)]
pub(in crate::basis::room) enum Placement {
    Ready(Ready),
    Occupied {
        occupancy: Occupancy,
        leave: Option<LeaveRequest>,
    },
    Waiting {
        occupancy: Occupancy,
        park: Park,
        next: OccupancyId,
    },
}
