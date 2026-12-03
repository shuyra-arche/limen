//! Joint admission and delivery of a resolved source observation.

use crate::{
    basis::{
        pend::Registration,
        room::{self, Occupancy, Room},
        sign::{ObservationId, WaitResult},
        unit::{Lifecycle, Queue},
    },
    metal::{
        processor::treaty::{Continuation, ProcessorId},
        sync::treaty::TurnAccess,
    },
};

use super::{Current, Error, UnitPool};

pub(super) fn check_arm(
    held: &mut TurnAccess<'_>,
    current: &Current,
    original: Occupancy,
    timed: bool,
) -> Result<&'static Continuation, Error> {
    let units = held.access(&current.units.state).expect("Unit");
    units.check_wait_result_slot(current.unit)?;
    let (binding, continuation) = units.live(current.unit)?;
    if current.funded.is_some()
        || binding.queue != Queue::Ordinary
        || (timed && binding.affinity != Some(ProcessorId::new(original.processor())))
    {
        return Err(Error::Unsupported);
    }
    held.access(&current.room.state)
        .expect("Room")
        .check_observation_arm(original)?;
    Ok(continuation)
}

/// Timed registrations have already been unlinked by the caller. The
/// original machine departure, branch release and ready insertion still
/// share this final protected transition.
pub(super) fn deliver_result(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    wait: ObservationId,
    original: Occupancy,
    outcome: impl Into<WaitResult>,
    grant: Option<Registration>,
) -> Result<bool, Error> {
    let pool = held.access(&units.state).expect("Unit");
    let unit = original.unit();
    let live = match pool.lifecycle(unit)? {
        Lifecycle::Live => {
            pool.check_wait_result_slot(unit)?;
            true
        }
        Lifecycle::Ending => false,
        Lifecycle::Ended(_) => return Err(Error::Gone),
    };
    match held
        .access(&room.state)
        .expect("Room")
        .settle_observation(original, wait)
    {
        Ok(()) => {
            if let Some(grant) = grant {
                grant
                    .unregister(held)
                    .expect("original retained observation branch");
            }
            if live {
                held.access(&units.state)
                    .expect("Unit")
                    .set_observed_result(unit, wait, outcome.into());
            }
            Ok(true)
        }
        Err(room::Error::Busy) => Ok(false),
        Err(error) => Err(error.into()),
    }
}
