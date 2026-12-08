//! Joint admission and delivery of a resolved source observation.

use crate::{
    basis::{
        room::{self, Class, Occupancy, Room},
        sign::{TockId, WaitResult},
        unit::{Lifecycle, UnitId},
    },
    metal::{
        processor::treaty::{Continuation, ProcessorId},
        sync::treaty::TurnAccess,
    },
};

use super::Error;
use crate::cross::continuation::{Current, UnitPool};

pub(super) fn check_arm(
    held: &mut TurnAccess<'_>,
    current: &Current,
    original: Occupancy,
    timed: bool,
) -> Result<&'static Continuation, Error> {
    let units = held.access(&current.units.state).expect("Unit");
    units.check_wait_result_slot(current.id())?;
    let (binding, continuation) = units.live(current.id())?;
    if current.fund_entry().is_some()
        || binding.class != Class::Ordinary
        || (timed && binding.affinity != Some(ProcessorId::new(original.processor())))
    {
        return Err(Error::Unsupported);
    }
    held.access(&current.room.state)
        .expect("Room")
        .check_observation_arm(original)?;
    Ok(continuation)
}

/// Deliver the winning result after its sources have retired and Room has
/// accepted the original machine departure.
pub(super) fn deliver_result(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    wait: TockId,
    original: Occupancy,
    outcome: WaitResult,
) -> Result<bool, Error> {
    enum Destination {
        Receive(UnitId),
        SettleOnly,
    }

    let pool = held.access(&units.state).expect("Unit");
    let unit = original.unit();
    let destination = match pool.lifecycle(unit)? {
        Lifecycle::Living => {
            pool.check_wait_result_slot(unit)?;
            Destination::Receive(unit)
        }
        Lifecycle::Ending => Destination::SettleOnly,
        Lifecycle::Ended(_) => return Err(Error::Gone),
    };
    match held
        .access(&room.state)
        .expect("Room")
        .settle_observation(original, wait)
    {
        Ok(()) => {
            if let Destination::Receive(unit) = destination {
                held.access(&units.state)
                    .expect("Unit")
                    .set_observed_result(unit, wait, outcome);
            }
            Ok(true)
        }
        Err(room::Error::Busy) => Ok(false),
        Err(error) => Err(error.into()),
    }
}
